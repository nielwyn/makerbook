//! Order state machine: one instance per executor, keyed by client order id.

use std::collections::{BTreeMap, BTreeSet};

use makerbook_domain::{
    ClientOrderId, Decimal, DomainError, Fill, Order, OrderRequest, OrderStatus, Side, TsMs,
};
use rust_decimal::RoundingStrategy;

use crate::ExecError;

/// Tracks every order of one executor and enforces the C1 status transition table.
#[derive(Debug, Clone, Default)]
pub struct OrderState {
    orders: BTreeMap<ClientOrderId, Order>,
    fills: BTreeSet<(ClientOrderId, String)>,
}

fn unknown(id: &ClientOrderId) -> ExecError {
    ExecError::UnknownOrder(id.as_str().to_string())
}

impl OrderState {
    /// An empty state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a pending_new order for `req`. A known client order id returns the existing
    /// order unchanged.
    pub fn insert(&mut self, req: &OrderRequest) -> Order {
        self.orders
            .entry(req.client_order_id.clone())
            .or_insert_with(|| Order {
                client_order_id: req.client_order_id.clone(),
                exchange_order_id: None,
                strategy_id: req.strategy_id,
                symbol: req.symbol.clone(),
                side: req.side,
                order_type: req.order_type,
                time_in_force: req.time_in_force,
                price: req.price,
                qty: req.qty,
                filled_qty: Decimal::ZERO,
                avg_fill_price: None,
                status: OrderStatus::PendingNew,
                mode: req.mode,
                reject_reason: None,
                created_ms: req.ts_ms,
                updated_ms: req.ts_ms,
            })
            .clone()
    }

    /// Moves an order to `next` if the C1 table allows it. `reason` (if any) is stored as
    /// the order's reject_reason.
    pub fn transition(
        &mut self,
        id: &ClientOrderId,
        next: OrderStatus,
        ts_ms: TsMs,
        reason: Option<String>,
    ) -> Result<Order, ExecError> {
        let order = self.orders.get_mut(id).ok_or_else(|| unknown(id))?;
        if !order.status.can_transition_to(next) {
            return Err(ExecError::InvalidTransition {
                from: order.status,
                to: next,
            });
        }
        order.status = next;
        order.updated_ms = ts_ms;
        if reason.is_some() {
            order.reject_reason = reason;
        }
        Ok(order.clone())
    }

    /// Reopens an order that was closed locally without the exchange saying so (a write-off
    /// after repeated "not found" lookups) once the exchange shows it after all: status
    /// back to new (partially_filled when it has fills), reject_reason cleared. This is the
    /// only way out of a terminal status; callers use it only for their own write-offs.
    pub fn revive(&mut self, id: &ClientOrderId, ts_ms: TsMs) -> Result<Order, ExecError> {
        let order = self.orders.get_mut(id).ok_or_else(|| unknown(id))?;
        if order.status.is_open() {
            return Ok(order.clone());
        }
        order.status = if order.filled_qty > Decimal::ZERO {
            OrderStatus::PartiallyFilled
        } else {
            OrderStatus::New
        };
        order.reject_reason = None;
        order.updated_ms = order.updated_ms.max(ts_ms);
        Ok(order.clone())
    }

    /// Records the exchange's order id.
    pub fn set_exchange_order_id(
        &mut self,
        id: &ClientOrderId,
        exchange_order_id: String,
    ) -> Result<(), ExecError> {
        let order = self.orders.get_mut(id).ok_or_else(|| unknown(id))?;
        order.exchange_order_id = Some(exchange_order_id);
        Ok(())
    }

    /// Applies a fill. A duplicate (client_order_id, fill_id) returns Ok(None); otherwise
    /// the updated order.
    pub fn apply_fill(&mut self, fill: &Fill) -> Result<Option<Order>, ExecError> {
        let key = (fill.client_order_id.clone(), fill.fill_id.clone());
        if self.fills.contains(&key) {
            return Ok(None);
        }
        let id = &fill.client_order_id;
        let order = self.orders.get_mut(id).ok_or_else(|| unknown(id))?;
        if fill.qty <= Decimal::ZERO {
            return Err(ExecError::Domain(DomainError::InvalidValue(format!(
                "fill qty {} must be > 0",
                fill.qty
            ))));
        }
        let remaining = order.qty - order.filled_qty;
        if fill.qty > remaining {
            return Err(ExecError::Overfill {
                qty: fill.qty,
                remaining,
            });
        }
        let new_filled = order.filled_qty + fill.qty;
        let next = if new_filled == order.qty {
            OrderStatus::Filled
        } else {
            OrderStatus::PartiallyFilled
        };
        if !order.status.can_transition_to(next) {
            return Err(ExecError::InvalidTransition {
                from: order.status,
                to: next,
            });
        }
        let prev_value = order.avg_fill_price.unwrap_or(Decimal::ZERO) * order.filled_qty;
        let avg = ((prev_value + fill.price * fill.qty) / new_filled)
            .round_dp_with_strategy(18, RoundingStrategy::MidpointAwayFromZero);
        order.filled_qty = new_filled;
        order.avg_fill_price = Some(avg);
        order.status = next;
        order.updated_ms = fill.ts_ms;
        let out = order.clone();
        self.fills.insert(key);
        Ok(Some(out))
    }

    /// The order with this id.
    pub fn get(&self, id: &ClientOrderId) -> Option<&Order> {
        self.orders.get(id)
    }

    /// Every known order, in client_order_id order.
    pub fn orders(&self) -> impl Iterator<Item = &Order> + '_ {
        self.orders.values()
    }

    /// Open orders sorted by (created_ms, client_order_id).
    pub fn open_orders(&self) -> Vec<Order> {
        let mut v: Vec<Order> = self
            .orders
            .values()
            .filter(|o| o.status.is_open())
            .cloned()
            .collect();
        v.sort_by(|a, b| {
            (a.created_ms, &a.client_order_id).cmp(&(b.created_ms, &b.client_order_id))
        });
        v
    }

    /// Σ remaining·price over open buys that have a price.
    pub fn open_buy_reserved_quote(&self) -> Decimal {
        self.orders
            .values()
            .filter(|o| o.status.is_open() && o.side == Side::Buy)
            .filter_map(|o| o.price.map(|p| (o.qty - o.filled_qty) * p))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::{Liquidity, Mode, OrderType, Symbol, TimeInForce};
    use rust_decimal_macros::dec;

    fn id(s: &str) -> ClientOrderId {
        ClientOrderId::parse(s).unwrap()
    }
    fn req(cid: &str, side: Side, qty: Decimal, price: Option<Decimal>, ts: TsMs) -> OrderRequest {
        OrderRequest {
            client_order_id: id(cid),
            strategy_id: None,
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            side,
            order_type: if price.is_some() {
                OrderType::Limit
            } else {
                OrderType::Market
            },
            time_in_force: TimeInForce::Gtc,
            qty,
            price,
            mode: Mode::Paper,
            ts_ms: ts,
        }
    }
    fn fill(cid: &str, fid: &str, qty: Decimal, price: Decimal, ts: TsMs) -> Fill {
        Fill {
            fill_id: fid.to_string(),
            client_order_id: id(cid),
            strategy_id: None,
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            side: Side::Buy,
            price,
            qty,
            fee: Decimal::ZERO,
            fee_asset: "USDT".to_string(),
            liquidity: Liquidity::Maker,
            mode: Mode::Paper,
            ts_ms: ts,
        }
    }

    #[test]
    fn insert_is_pending_new_and_idempotent() {
        let mut s = OrderState::new();
        let o = s.insert(&req("a", Side::Buy, dec!(1), Some(dec!(10)), 5));
        assert_eq!(o.status, OrderStatus::PendingNew);
        assert_eq!(o.filled_qty, Decimal::ZERO);
        assert_eq!((o.created_ms, o.updated_ms), (5, 5));
        s.transition(&id("a"), OrderStatus::New, 6, None).unwrap();
        let again = s.insert(&req("a", Side::Sell, dec!(9), None, 99));
        assert_eq!(again.status, OrderStatus::New);
        assert_eq!(again.qty, dec!(1));
        assert_eq!(again.side, Side::Buy);
        assert_eq!(s.get(&id("a")), Some(&again));
        assert_eq!(s.get(&id("zz")), None);
    }

    #[test]
    fn transitions_follow_table() {
        let mut s = OrderState::new();
        s.insert(&req("a", Side::Buy, dec!(1), Some(dec!(10)), 0));
        assert!(s.transition(&id("a"), OrderStatus::New, 1, None).is_ok());
        assert_eq!(
            s.transition(&id("a"), OrderStatus::Rejected, 2, None),
            Err(ExecError::InvalidTransition {
                from: OrderStatus::New,
                to: OrderStatus::Rejected
            })
        );
        assert_eq!(
            s.transition(&id("a"), OrderStatus::PendingNew, 2, None)
                .unwrap_err(),
            ExecError::InvalidTransition {
                from: OrderStatus::New,
                to: OrderStatus::PendingNew
            }
        );
        let o = s
            .transition(&id("a"), OrderStatus::Canceled, 3, None)
            .unwrap();
        assert_eq!((o.status, o.updated_ms), (OrderStatus::Canceled, 3));
        assert!(s.transition(&id("a"), OrderStatus::New, 4, None).is_err());

        s.insert(&req("b", Side::Buy, dec!(1), Some(dec!(10)), 0));
        let r = s
            .transition(&id("b"), OrderStatus::Rejected, 1, Some("nope".into()))
            .unwrap();
        assert_eq!(r.reject_reason.as_deref(), Some("nope"));
        assert_eq!(
            s.transition(&id("x"), OrderStatus::New, 1, None),
            Err(ExecError::UnknownOrder("x".into()))
        );
    }

    #[test]
    fn revive_reopens_a_written_off_order() {
        let mut s = OrderState::new();
        s.insert(&req("a", Side::Buy, dec!(1), Some(dec!(10)), 0));
        s.transition(&id("a"), OrderStatus::Rejected, 1, Some("gone".into()))
            .unwrap();
        let o = s.revive(&id("a"), 5).unwrap();
        assert_eq!(
            (o.status, o.reject_reason, o.updated_ms),
            (OrderStatus::New, None, 5)
        );
        // Open already: unchanged.
        assert_eq!(s.revive(&id("a"), 9).unwrap().updated_ms, 5);
        s.apply_fill(&fill("a", "f1", dec!(0.5), dec!(10), 6))
            .unwrap();
        s.transition(&id("a"), OrderStatus::Expired, 7, None)
            .unwrap();
        assert_eq!(
            s.revive(&id("a"), 8).unwrap().status,
            OrderStatus::PartiallyFilled
        );
        assert!(matches!(
            s.revive(&id("zz"), 1),
            Err(ExecError::UnknownOrder(_))
        ));
    }

    #[test]
    fn exchange_order_id() {
        let mut s = OrderState::new();
        s.insert(&req("a", Side::Buy, dec!(1), Some(dec!(10)), 0));
        s.set_exchange_order_id(&id("a"), "123".into()).unwrap();
        assert_eq!(
            s.get(&id("a")).unwrap().exchange_order_id.as_deref(),
            Some("123")
        );
        assert!(matches!(
            s.set_exchange_order_id(&id("b"), "1".into()),
            Err(ExecError::UnknownOrder(_))
        ));
    }

    #[test]
    fn fills_partial_then_filled_weighted_avg() {
        let mut s = OrderState::new();
        s.insert(&req("a", Side::Buy, dec!(3), Some(dec!(10)), 0));
        s.transition(&id("a"), OrderStatus::New, 1, None).unwrap();
        let o = s
            .apply_fill(&fill("a", "1", dec!(1), dec!(10), 2))
            .unwrap()
            .unwrap();
        assert_eq!(o.status, OrderStatus::PartiallyFilled);
        assert_eq!(o.filled_qty, dec!(1));
        assert_eq!(o.avg_fill_price, Some(dec!(10)));
        assert_eq!(o.updated_ms, 2);
        // duplicate ignored
        assert_eq!(
            s.apply_fill(&fill("a", "1", dec!(1), dec!(10), 3)),
            Ok(None)
        );
        let o = s
            .apply_fill(&fill("a", "2", dec!(2), dec!(11), 4))
            .unwrap()
            .unwrap();
        assert_eq!(o.status, OrderStatus::Filled);
        assert_eq!(o.filled_qty, dec!(3));
        // (10 + 22) / 3 = 10.666.. rounded to 18 dp half away from zero
        assert_eq!(o.avg_fill_price, Some(dec!(10.666666666666666667)));
    }

    #[test]
    fn overfill_rejected() {
        let mut s = OrderState::new();
        s.insert(&req("a", Side::Buy, dec!(1), Some(dec!(10)), 0));
        assert_eq!(
            s.apply_fill(&fill("a", "1", dec!(2), dec!(10), 1)),
            Err(ExecError::Overfill {
                qty: dec!(2),
                remaining: dec!(1)
            })
        );
        assert_eq!(s.get(&id("a")).unwrap().filled_qty, Decimal::ZERO);
        assert!(matches!(
            s.apply_fill(&fill("zz", "1", dec!(1), dec!(10), 1)),
            Err(ExecError::UnknownOrder(_))
        ));
    }

    #[test]
    fn open_orders_sorted_and_reserved_quote() {
        let mut s = OrderState::new();
        s.insert(&req("c", Side::Buy, dec!(2), Some(dec!(10)), 1));
        s.insert(&req("b", Side::Buy, dec!(1), Some(dec!(20)), 1));
        s.insert(&req("a", Side::Buy, dec!(1), Some(dec!(5)), 2));
        s.insert(&req("s", Side::Sell, dec!(1), Some(dec!(50)), 0));
        s.insert(&req("m", Side::Buy, dec!(1), None, 0));
        s.insert(&req("x", Side::Buy, dec!(1), Some(dec!(100)), 0));
        s.transition(&id("x"), OrderStatus::Canceled, 1, None)
            .unwrap();
        s.apply_fill(&fill("c", "1", dec!(1), dec!(10), 3)).unwrap();
        let ids: Vec<String> = s
            .open_orders()
            .iter()
            .map(|o| o.client_order_id.as_str().to_string())
            .collect();
        assert_eq!(ids, ["m", "s", "b", "c", "a"]);
        // c: 1*10, b: 1*20, a: 1*5; market buy and sell excluded; canceled excluded
        assert_eq!(s.open_buy_reserved_quote(), dec!(35));
    }
}
