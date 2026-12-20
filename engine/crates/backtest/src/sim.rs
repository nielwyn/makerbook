//! Candle-based fill model. Full fills only; pessimistic tick rounding of slipped prices.
//!
//! - Market: the first eligible candle's open, buy × (1+slip), sell × (1−slip); taker.
//! - LimitMaker: checked against the book when it is placed (the runner rejects one that
//!   would immediately match, like the paper executor). Once placed it rests on the book, so
//!   a later open through the limit does not cancel it: a buy fills at the limit when
//!   `low < limit` (a gap-down open counts), a sell when `high > limit`; maker. This is the
//!   paper executor's trade-through rule.
//! - Limit GTC: if marketable at the first eligible open it takes at the slipped open capped
//!   at the limit; otherwise it rests like a LimitMaker.
//! - Limit IOC/FOK: first eligible open only; marketable → taker (slipped, capped), else expired.
//!
//! Lookahead guard: an order created at T only sees 1m candles with `open_time_ms > T`.

use makerbook_domain::{
    Candle, Decimal, Liquidity, Order, OrderType, Price, Side, SymbolRules, TimeInForce,
};

/// Result of matching one open order against one 1m candle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimOutcome {
    /// Nothing happens on this candle.
    Rest,
    /// Fill the whole remaining quantity at `price`.
    Fill {
        /// Fill price (on the tick grid).
        price: Price,
        /// Maker or taker.
        liquidity: Liquidity,
    },
    /// The order expires with this reason.
    Expire {
        /// Why it expired.
        reason: String,
    },
}

/// Whether a LimitMaker at `limit` would match the book `(bid, ask)` it is placed against
/// (buy at or above the ask, sell at or below the bid). Such an order is rejected.
pub fn would_match_on_placement(side: Side, limit: Price, bid: Price, ask: Price) -> bool {
    match side {
        Side::Buy => limit >= ask,
        Side::Sell => limit <= bid,
    }
}

/// Whether `candle` may fill `order` (opens strictly after the order was created).
pub fn is_eligible(order: &Order, candle: &Candle) -> bool {
    candle.open_time_ms > order.created_ms
}

/// Slipped price at `open`, rounded against the trader (buy ceil, sell floor).
pub fn slipped_price(open: Price, side: Side, slippage_bps: Decimal, rules: &SymbolRules) -> Price {
    let slip = slippage_bps / Decimal::from(10_000);
    match side {
        Side::Buy => rules.round_price(open * (Decimal::ONE + slip), Side::Sell),
        Side::Sell => rules.round_price(open * (Decimal::ONE - slip), Side::Buy),
    }
}

fn marketable(side: Side, limit: Price, open: Price) -> bool {
    match side {
        Side::Buy => limit >= open,
        Side::Sell => limit <= open,
    }
}

/// Taker fill at the slipped open, capped at the limit price.
fn capped_taker(
    order: &Order,
    limit: Price,
    open: Price,
    slippage_bps: Decimal,
    rules: &SymbolRules,
) -> SimOutcome {
    let p = slipped_price(open, order.side, slippage_bps, rules);
    let price = match order.side {
        Side::Buy => p.min(limit),
        Side::Sell => p.max(limit),
    };
    SimOutcome::Fill {
        price,
        liquidity: Liquidity::Taker,
    }
}

/// Matches `order` against `candle`. `first_eligible` is true for the first eligible candle
/// the order sees. Ineligible candles (see [`is_eligible`]) and non-open orders → `Rest`.
pub fn sim_order(
    order: &Order,
    candle: &Candle,
    first_eligible: bool,
    slippage_bps: Decimal,
    rules: &SymbolRules,
) -> SimOutcome {
    if !order.status.is_open() || !is_eligible(order, candle) {
        return SimOutcome::Rest;
    }
    let open = candle.open;
    if order.order_type == OrderType::Market {
        return SimOutcome::Fill {
            price: slipped_price(open, order.side, slippage_bps, rules),
            liquidity: Liquidity::Taker,
        };
    }
    let Some(limit) = order.price else {
        return SimOutcome::Expire {
            reason: "limit order without price".to_string(),
        };
    };
    let ioc = order.order_type == OrderType::Limit
        && matches!(order.time_in_force, TimeInForce::Ioc | TimeInForce::Fok);
    // A resting LimitMaker was already checked against the book at placement; a gap through
    // it at the next open fills it at the limit (below), it does not expire.
    if first_eligible && order.order_type == OrderType::Limit && marketable(order.side, limit, open)
    {
        return capped_taker(order, limit, open, slippage_bps, rules);
    }
    if ioc {
        return SimOutcome::Expire {
            reason: format!("{} not marketable at open", order.time_in_force),
        };
    }
    let through = match order.side {
        Side::Buy => candle.low < limit,
        Side::Sell => candle.high > limit,
    };
    if through {
        SimOutcome::Fill {
            price: limit,
            liquidity: Liquidity::Maker,
        }
    } else {
        SimOutcome::Rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::{ClientOrderId, Interval, Mode, OrderStatus, Symbol};
    use rust_decimal_macros::dec;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").expect("valid")
    }

    fn rules() -> SymbolRules {
        SymbolRules::new(btc(), dec!(0.01), dec!(0.00001), dec!(0.00001), dec!(5)).expect("ok")
    }

    fn order(side: Side, ty: OrderType, tif: TimeInForce, price: Option<Price>) -> Order {
        Order {
            client_order_id: ClientOrderId::parse("o1").expect("id"),
            exchange_order_id: None,
            strategy_id: None,
            symbol: btc(),
            side,
            order_type: ty,
            time_in_force: tif,
            price,
            qty: dec!(1),
            filled_qty: dec!(0),
            avg_fill_price: None,
            status: OrderStatus::New,
            mode: Mode::Backtest,
            reject_reason: None,
            created_ms: 59_999,
            updated_ms: 59_999,
        }
    }

    fn candle(open_ms: i64, o: Decimal, h: Decimal, l: Decimal, c: Decimal) -> Candle {
        Candle {
            symbol: btc(),
            interval: Interval::M1,
            open_time_ms: open_ms,
            close_time_ms: open_ms + 59_999,
            open: o,
            high: h,
            low: l,
            close: c,
            volume: dec!(1),
            quote_volume: dec!(100),
            trades: 1,
            closed: true,
        }
    }

    fn c1() -> Candle {
        candle(60_000, dec!(100), dec!(102), dec!(98), dec!(101))
    }

    fn fill(price: Decimal, liquidity: Liquidity) -> SimOutcome {
        SimOutcome::Fill { price, liquidity }
    }

    #[test]
    fn market_slips_both_sides_with_pessimistic_rounding() {
        let r = rules();
        let c = candle(60_000, dec!(100.03), dec!(101), dec!(99), dec!(100));
        // 100.03 * 1.001 = 100.13003 → ceil 100.14
        let b = order(Side::Buy, OrderType::Market, TimeInForce::Gtc, None);
        assert_eq!(
            sim_order(&b, &c, true, dec!(10), &r),
            fill(dec!(100.14), Liquidity::Taker)
        );
        // 100.03 * 0.999 = 99.92997 → floor 99.92
        let s = order(Side::Sell, OrderType::Market, TimeInForce::Gtc, None);
        assert_eq!(
            sim_order(&s, &c, true, dec!(10), &r),
            fill(dec!(99.92), Liquidity::Taker)
        );
        assert_eq!(slipped_price(dec!(100), Side::Buy, dec!(0), &r), dec!(100));
    }

    #[test]
    fn resting_fills_only_strictly_through() {
        let r = rules();
        let b = order(
            Side::Buy,
            OrderType::LimitMaker,
            TimeInForce::Gtc,
            Some(dec!(98)),
        );
        assert_eq!(sim_order(&b, &c1(), true, dec!(5), &r), SimOutcome::Rest); // low == limit
        let b = order(
            Side::Buy,
            OrderType::LimitMaker,
            TimeInForce::Gtc,
            Some(dec!(98.5)),
        );
        assert_eq!(
            sim_order(&b, &c1(), true, dec!(5), &r),
            fill(dec!(98.5), Liquidity::Maker)
        );
        let s = order(
            Side::Sell,
            OrderType::Limit,
            TimeInForce::Gtc,
            Some(dec!(102)),
        );
        assert_eq!(sim_order(&s, &c1(), true, dec!(5), &r), SimOutcome::Rest); // high == limit
        let s = order(
            Side::Sell,
            OrderType::Limit,
            TimeInForce::Gtc,
            Some(dec!(101.5)),
        );
        assert_eq!(
            sim_order(&s, &c1(), false, dec!(5), &r),
            fill(dec!(101.5), Liquidity::Maker)
        );
    }

    /// Review item 15: a resting LimitMaker whose next open gaps through the limit is filled
    /// at the limit (as paper/live would), not dropped.
    #[test]
    fn limit_maker_gap_through_fills_at_limit() {
        let r = rules();
        // Buy at 100.5, next open 100 (below the bid): fills at 100.5, maker.
        let b = order(
            Side::Buy,
            OrderType::LimitMaker,
            TimeInForce::Gtc,
            Some(dec!(100.5)),
        );
        assert_eq!(
            sim_order(&b, &c1(), true, dec!(5), &r),
            fill(dec!(100.5), Liquidity::Maker)
        );
        let s = order(
            Side::Sell,
            OrderType::LimitMaker,
            TimeInForce::Gtc,
            Some(dec!(99)),
        );
        for first in [true, false] {
            assert_eq!(
                sim_order(&s, &c1(), first, dec!(5), &r),
                fill(dec!(99), Liquidity::Maker)
            );
        }
    }

    #[test]
    fn placement_match_check() {
        assert!(would_match_on_placement(
            Side::Buy,
            dec!(100.01),
            dec!(99.99),
            dec!(100.01)
        ));
        assert!(!would_match_on_placement(
            Side::Buy,
            dec!(99.99),
            dec!(99.99),
            dec!(100.01)
        ));
        assert!(would_match_on_placement(
            Side::Sell,
            dec!(99.99),
            dec!(99.99),
            dec!(100.01)
        ));
        assert!(!would_match_on_placement(
            Side::Sell,
            dec!(100.01),
            dec!(99.99),
            dec!(100.01)
        ));
    }

    #[test]
    fn marketable_limit_gtc_takes_capped() {
        let r = rules();
        // 100 * 1.01 = 101 capped at 100.5
        let b = order(
            Side::Buy,
            OrderType::Limit,
            TimeInForce::Gtc,
            Some(dec!(100.5)),
        );
        assert_eq!(
            sim_order(&b, &c1(), true, dec!(100), &r),
            fill(dec!(100.5), Liquidity::Taker)
        );
        // 100 * 1.0005 = 100.05 below the cap
        assert_eq!(
            sim_order(&b, &c1(), true, dec!(5), &r),
            fill(dec!(100.05), Liquidity::Taker)
        );
        let s = order(
            Side::Sell,
            OrderType::Limit,
            TimeInForce::Gtc,
            Some(dec!(99.5)),
        );
        assert_eq!(
            sim_order(&s, &c1(), true, dec!(100), &r),
            fill(dec!(99.5), Liquidity::Taker)
        );
    }

    #[test]
    fn ioc_fills_or_expires_on_first_candle() {
        let r = rules();
        let b = order(
            Side::Buy,
            OrderType::Limit,
            TimeInForce::Ioc,
            Some(dec!(99)),
        );
        assert_eq!(
            sim_order(&b, &c1(), true, dec!(5), &r),
            SimOutcome::Expire {
                reason: "ioc not marketable at open".into()
            }
        );
        let b = order(
            Side::Buy,
            OrderType::Limit,
            TimeInForce::Fok,
            Some(dec!(101)),
        );
        assert_eq!(
            sim_order(&b, &c1(), true, dec!(5), &r),
            fill(dec!(100.05), Liquidity::Taker)
        );
    }

    #[test]
    fn lookahead_guard() {
        let r = rules();
        let mut b = order(Side::Buy, OrderType::Market, TimeInForce::Gtc, None);
        b.created_ms = 60_000; // == candle open
        assert!(!is_eligible(&b, &c1()));
        assert_eq!(sim_order(&b, &c1(), true, dec!(5), &r), SimOutcome::Rest);
        b.created_ms = 70_000; // inside the candle
        assert_eq!(sim_order(&b, &c1(), true, dec!(5), &r), SimOutcome::Rest);
        b.created_ms = 59_999;
        assert!(is_eligible(&b, &c1()));
        assert!(matches!(
            sim_order(&b, &c1(), true, dec!(5), &r),
            SimOutcome::Fill { .. }
        ));
    }

    #[test]
    fn terminal_orders_rest() {
        let mut b = order(Side::Buy, OrderType::Market, TimeInForce::Gtc, None);
        b.status = OrderStatus::Filled;
        assert_eq!(
            sim_order(&b, &c1(), true, dec!(5), &rules()),
            SimOutcome::Rest
        );
    }
}
