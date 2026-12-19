//! Engine events.

use serde::{Deserialize, Serialize};

use crate::{Fill, Order, Position, Signal, StrategyId, StrategyState, TsMs};

/// What the engine emits. engine_run_id is added by the gRPC layer (§C5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineEvent {
    /// Sequence number within the engine run, starting at 1, without gaps.
    pub seq: u64,
    /// Engine wall-clock time when the event was produced.
    pub ts_ms: TsMs,
    /// The event itself.
    pub payload: EventPayload,
}

/// Event payload, tagged by the §C1 event kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum EventPayload {
    /// An order changed.
    OrderUpdate(Order),
    /// An order was (partly) filled.
    Fill(Fill),
    /// A position changed.
    Position(Position),
    /// A strategy changed state.
    StrategyStatus {
        /// The strategy.
        strategy_id: StrategyId,
        /// Its new state.
        state: StrategyState,
        /// Optional detail, e.g. an error message.
        message: Option<String>,
    },
    /// A strategy emitted a signal.
    Signal(Signal),
    /// The risk manager rejected a signal.
    RiskRejected {
        /// The strategy.
        strategy_id: StrategyId,
        /// The rejected signal.
        signal: Signal,
        /// Why it was rejected.
        reason: String,
    },
    /// The kill switch was engaged.
    Halted {
        /// Why.
        reason: String,
        /// Number of open orders canceled.
        canceled_orders: u32,
    },
    /// Trading was resumed after a halt.
    Resumed {
        /// Why.
        reason: String,
    },
}

impl EventPayload {
    /// The §C1 event kind string, e.g. "order_update".
    pub fn kind(&self) -> &'static str {
        match self {
            EventPayload::OrderUpdate(_) => "order_update",
            EventPayload::Fill(_) => "fill",
            EventPayload::Position(_) => "position",
            EventPayload::StrategyStatus { .. } => "strategy_status",
            EventPayload::Signal(_) => "signal",
            EventPayload::RiskRejected { .. } => "risk_rejected",
            EventPayload::Halted { .. } => "halted",
            EventPayload::Resumed { .. } => "resumed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ClientOrderId, Liquidity, Mode, OrderStatus, OrderType, Side, SignalSize, Symbol,
        TimeInForce, Urgency,
    };
    use rust_decimal_macros::dec;

    fn sid() -> StrategyId {
        StrategyId(uuid::Uuid::nil())
    }

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    fn signal() -> Signal {
        Signal {
            strategy_id: sid(),
            symbol: btc(),
            side: Side::Buy,
            size: SignalSize::QuoteAmount(dec!(25)),
            limit_price: None,
            urgency: Urgency::Urgent,
            reason: "dca".into(),
            ts_ms: 5,
        }
    }

    fn payloads() -> Vec<EventPayload> {
        let order = Order {
            client_order_id: ClientOrderId::parse("mb1").unwrap(),
            exchange_order_id: None,
            strategy_id: Some(sid()),
            symbol: btc(),
            side: Side::Buy,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Gtc,
            price: Some(dec!(100)),
            qty: dec!(1),
            filled_qty: dec!(0.5),
            avg_fill_price: Some(dec!(100)),
            status: OrderStatus::PartiallyFilled,
            mode: Mode::Paper,
            reject_reason: None,
            created_ms: 1,
            updated_ms: 2,
        };
        let fill = Fill {
            fill_id: "1".into(),
            client_order_id: order.client_order_id.clone(),
            strategy_id: Some(sid()),
            symbol: btc(),
            side: Side::Buy,
            price: dec!(100),
            qty: dec!(0.5),
            fee: dec!(0.05),
            fee_asset: "USDT".into(),
            liquidity: Liquidity::Taker,
            mode: Mode::Paper,
            ts_ms: 2,
        };
        vec![
            EventPayload::OrderUpdate(order),
            EventPayload::Fill(fill),
            EventPayload::Position(Position::flat(sid(), btc(), 3)),
            EventPayload::StrategyStatus {
                strategy_id: sid(),
                state: StrategyState::Running,
                message: Some("ok".into()),
            },
            EventPayload::Signal(signal()),
            EventPayload::RiskRejected {
                strategy_id: sid(),
                signal: signal(),
                reason: "max_order_quote".into(),
            },
            EventPayload::Halted {
                reason: "manual".into(),
                canceled_orders: 2,
            },
            EventPayload::Resumed {
                reason: "manual".into(),
            },
        ]
    }

    #[test]
    fn every_payload_round_trips_and_kind_matches() {
        let kinds: Vec<&str> = payloads().iter().map(|p| p.kind()).collect();
        assert_eq!(
            kinds,
            [
                "order_update",
                "fill",
                "position",
                "strategy_status",
                "signal",
                "risk_rejected",
                "halted",
                "resumed"
            ]
        );
        for (i, payload) in payloads().into_iter().enumerate() {
            let ev = EngineEvent {
                seq: i as u64 + 1,
                ts_ms: 10,
                payload,
            };
            let j = serde_json::to_value(&ev).unwrap();
            assert_eq!(j["payload"]["kind"], ev.payload.kind());
            assert!(j["payload"].get("data").is_some());
            assert_eq!(serde_json::from_value::<EngineEvent>(j).unwrap(), ev);
        }
    }

    #[test]
    fn decimals_inside_events_are_strings() {
        let ev = EventPayload::OrderUpdate(match payloads().remove(0) {
            EventPayload::OrderUpdate(o) => o,
            _ => unreachable!(),
        });
        let j = serde_json::to_value(&ev).unwrap();
        assert_eq!(j["data"]["filled_qty"], "0.5");
        assert_eq!(j["data"]["status"], "partially_filled");
    }
}
