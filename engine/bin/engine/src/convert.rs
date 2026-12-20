//! Pure conversions between `makerbook-domain` types and the generated protobuf types.
//!
//! Decimals travel as plain decimal strings. Enum value 0 (`*_UNSPECIFIED`) and unknown values
//! are rejected with `INVALID_ARGUMENT`.

use std::str::FromStr;

use makerbook_domain::{
    BacktestMetrics, BookLevel, Candle, ClientOrderId, Decimal, EngineEvent, EventPayload, Fill,
    Interval, Liquidity, Mode, Order, OrderStatus, OrderType, Position, RiskLimits, Side, Signal,
    SignalSize, StrategyId, StrategyKind, StrategyState, Symbol, TimeInForce, TopOfBook, Trade,
    Urgency,
};
use tonic::Status;

use crate::pb;

macro_rules! enum_map {
    ($to:ident, $from:ident, $dom:ident, $pb:ident, $kind:literal, { $($d:ident <=> $p:ident),+ $(,)? }) => {
        #[doc = concat!("Domain `", stringify!($dom), "` → proto enum value.")]
        pub fn $to(v: $dom) -> pb::$pb {
            match v {
                $($dom::$d => pb::$pb::$p,)+
            }
        }

        #[doc = concat!("Proto enum value → domain `", stringify!($dom), "`; unspecified/unknown → INVALID_ARGUMENT.")]
        pub fn $from(v: i32) -> Result<$dom, Status> {
            match pb::$pb::try_from(v) {
                $(Ok(pb::$pb::$p) => Ok($dom::$d),)+
                _ => Err(Status::invalid_argument(format!("invalid {}: {}", $kind, v))),
            }
        }
    };
}

enum_map!(side_to_pb, side_from_pb, Side, Side, "side", { Buy <=> Buy, Sell <=> Sell });
enum_map!(mode_to_pb, mode_from_pb, Mode, Mode, "mode", {
    Backtest <=> Backtest, Paper <=> Paper, Live <=> Live,
});
enum_map!(order_type_to_pb, order_type_from_pb, OrderType, OrderType, "order_type", {
    Limit <=> Limit, LimitMaker <=> LimitMaker, Market <=> Market,
});
enum_map!(time_in_force_to_pb, time_in_force_from_pb, TimeInForce, TimeInForce, "time_in_force", {
    Gtc <=> Gtc, Ioc <=> Ioc, Fok <=> Fok,
});
enum_map!(order_status_to_pb, order_status_from_pb, OrderStatus, OrderStatus, "order_status", {
    PendingNew <=> PendingNew, New <=> New, PartiallyFilled <=> PartiallyFilled,
    Filled <=> Filled, Canceled <=> Canceled, Rejected <=> Rejected, Expired <=> Expired,
});
enum_map!(liquidity_to_pb, liquidity_from_pb, Liquidity, Liquidity, "liquidity", {
    Maker <=> Maker, Taker <=> Taker,
});
enum_map!(interval_to_pb, interval_from_pb, Interval, Interval, "interval", {
    M1 <=> Interval1m, M5 <=> Interval5m, M15 <=> Interval15m,
    H1 <=> Interval1h, H4 <=> Interval4h, D1 <=> Interval1d,
});
enum_map!(strategy_kind_to_pb, strategy_kind_from_pb, StrategyKind, StrategyKind, "strategy_kind", {
    Dca <=> Dca, EmaCrossRsi <=> EmaCrossRsi, Ml <=> Ml, TrendVol <=> TrendVol,
});
enum_map!(strategy_state_to_pb, strategy_state_from_pb, StrategyState, StrategyState, "strategy_state", {
    Stopped <=> Stopped, Starting <=> Starting, Running <=> Running,
    Stopping <=> Stopping, Error <=> Error,
});
enum_map!(urgency_to_pb, urgency_from_pb, Urgency, Urgency, "urgency", {
    Passive <=> Passive, Urgent <=> Urgent,
});

/// Maps an exchange error to a gRPC status (C4 rule 9): unknown symbol → INVALID_ARGUMENT,
/// everything else → UNAVAILABLE.
pub fn exchange_status(context: &str, e: &makerbook_domain::ExchangeError) -> Status {
    match e {
        makerbook_domain::ExchangeError::NotFound(_) => {
            Status::invalid_argument(format!("{context}: {e}"))
        }
        _ => Status::unavailable(format!("{context}: {e}")),
    }
}

/// Parses a decimal string exactly; failure → INVALID_ARGUMENT naming the field.
pub fn decimal_from_pb(field: &str, s: &str) -> Result<Decimal, Status> {
    Decimal::from_str_exact(s.trim())
        .map_err(|_| Status::invalid_argument(format!("invalid decimal for {field}: {s:?}")))
}

fn opt_decimal_from_pb(field: &str, s: Option<&String>) -> Result<Option<Decimal>, Status> {
    s.map(|v| decimal_from_pb(field, v)).transpose()
}

/// Parses a symbol; failure → INVALID_ARGUMENT.
pub fn symbol_from_pb(field: &str, s: &str) -> Result<Symbol, Status> {
    Symbol::parse(s).map_err(|_| Status::invalid_argument(format!("invalid {field}: {s:?}")))
}

/// Parses a strategy/run UUID; failure → INVALID_ARGUMENT.
pub fn strategy_id_from_pb(field: &str, s: &str) -> Result<StrategyId, Status> {
    StrategyId::from_str(s).map_err(|_| Status::invalid_argument(format!("invalid {field}: {s:?}")))
}

fn opt_strategy_id_from_pb(field: &str, s: Option<&String>) -> Result<Option<StrategyId>, Status> {
    s.map(|v| strategy_id_from_pb(field, v)).transpose()
}

fn client_order_id_from_pb(s: &str) -> Result<ClientOrderId, Status> {
    ClientOrderId::parse(s)
        .map_err(|_| Status::invalid_argument(format!("invalid client_order_id: {s:?}")))
}

/// Domain order → proto.
pub fn order_to_pb(o: &Order) -> pb::Order {
    pb::Order {
        client_order_id: o.client_order_id.as_str().to_string(),
        exchange_order_id: o.exchange_order_id.clone(),
        strategy_id: o.strategy_id.map(|s| s.to_string()),
        symbol: o.symbol.to_string(),
        side: side_to_pb(o.side).into(),
        order_type: order_type_to_pb(o.order_type).into(),
        time_in_force: time_in_force_to_pb(o.time_in_force).into(),
        price: o.price.map(|p| p.to_string()),
        qty: o.qty.to_string(),
        filled_qty: o.filled_qty.to_string(),
        avg_fill_price: o.avg_fill_price.map(|p| p.to_string()),
        status: order_status_to_pb(o.status).into(),
        mode: mode_to_pb(o.mode).into(),
        reject_reason: o.reject_reason.clone(),
        created_ms: o.created_ms,
        updated_ms: o.updated_ms,
    }
}

/// Proto order → domain.
pub fn order_from_pb(o: &pb::Order) -> Result<Order, Status> {
    Ok(Order {
        client_order_id: client_order_id_from_pb(&o.client_order_id)?,
        exchange_order_id: o.exchange_order_id.clone(),
        strategy_id: opt_strategy_id_from_pb("strategy_id", o.strategy_id.as_ref())?,
        symbol: symbol_from_pb("symbol", &o.symbol)?,
        side: side_from_pb(o.side)?,
        order_type: order_type_from_pb(o.order_type)?,
        time_in_force: time_in_force_from_pb(o.time_in_force)?,
        price: opt_decimal_from_pb("price", o.price.as_ref())?,
        qty: decimal_from_pb("qty", &o.qty)?,
        filled_qty: decimal_from_pb("filled_qty", &o.filled_qty)?,
        avg_fill_price: opt_decimal_from_pb("avg_fill_price", o.avg_fill_price.as_ref())?,
        status: order_status_from_pb(o.status)?,
        mode: mode_from_pb(o.mode)?,
        reject_reason: o.reject_reason.clone(),
        created_ms: o.created_ms,
        updated_ms: o.updated_ms,
    })
}

/// Domain fill → proto.
pub fn fill_to_pb(f: &Fill) -> pb::Fill {
    pb::Fill {
        fill_id: f.fill_id.clone(),
        client_order_id: f.client_order_id.as_str().to_string(),
        strategy_id: f.strategy_id.map(|s| s.to_string()),
        symbol: f.symbol.to_string(),
        side: side_to_pb(f.side).into(),
        price: f.price.to_string(),
        qty: f.qty.to_string(),
        fee: f.fee.to_string(),
        fee_asset: f.fee_asset.clone(),
        liquidity: liquidity_to_pb(f.liquidity).into(),
        mode: mode_to_pb(f.mode).into(),
        ts_ms: f.ts_ms,
    }
}

/// Proto fill → domain.
pub fn fill_from_pb(f: &pb::Fill) -> Result<Fill, Status> {
    Ok(Fill {
        fill_id: f.fill_id.clone(),
        client_order_id: client_order_id_from_pb(&f.client_order_id)?,
        strategy_id: opt_strategy_id_from_pb("strategy_id", f.strategy_id.as_ref())?,
        symbol: symbol_from_pb("symbol", &f.symbol)?,
        side: side_from_pb(f.side)?,
        price: decimal_from_pb("price", &f.price)?,
        qty: decimal_from_pb("qty", &f.qty)?,
        fee: decimal_from_pb("fee", &f.fee)?,
        fee_asset: f.fee_asset.clone(),
        liquidity: liquidity_from_pb(f.liquidity)?,
        mode: mode_from_pb(f.mode)?,
        ts_ms: f.ts_ms,
    })
}

/// Domain position → proto.
pub fn position_to_pb(p: &Position) -> pb::Position {
    pb::Position {
        strategy_id: p.strategy_id.to_string(),
        symbol: p.symbol.to_string(),
        qty: p.qty.to_string(),
        avg_entry_price: p.avg_entry_price.to_string(),
        realized_pnl: p.realized_pnl.to_string(),
        fees_paid_quote: p.fees_paid_quote.to_string(),
        updated_ms: p.updated_ms,
        other_fees: p
            .other_fees
            .iter()
            .map(|(k, v)| (k.clone(), v.to_string()))
            .collect(),
    }
}

/// Proto position → domain. qty must be >= 0 (spot, long-only).
pub fn position_from_pb(p: &pb::Position) -> Result<Position, Status> {
    let qty = decimal_from_pb("position.qty", &p.qty)?;
    if qty < Decimal::ZERO {
        return Err(Status::invalid_argument("position.qty must be >= 0"));
    }
    Ok(Position {
        strategy_id: strategy_id_from_pb("position.strategy_id", &p.strategy_id)?,
        symbol: symbol_from_pb("position.symbol", &p.symbol)?,
        qty,
        avg_entry_price: decimal_from_pb("position.avg_entry_price", &p.avg_entry_price)?,
        realized_pnl: decimal_from_pb("position.realized_pnl", &p.realized_pnl)?,
        fees_paid_quote: decimal_from_pb("position.fees_paid_quote", &p.fees_paid_quote)?,
        other_fees: p
            .other_fees
            .iter()
            .map(|(k, v)| Ok((k.clone(), decimal_from_pb("position.other_fees", v)?)))
            .collect::<Result<_, Status>>()?,
        updated_ms: p.updated_ms,
    })
}

/// Domain candle → proto.
pub fn candle_to_pb(c: &Candle) -> pb::Candle {
    pb::Candle {
        symbol: c.symbol.to_string(),
        interval: interval_to_pb(c.interval).into(),
        open_time_ms: c.open_time_ms,
        close_time_ms: c.close_time_ms,
        open: c.open.to_string(),
        high: c.high.to_string(),
        low: c.low.to_string(),
        close: c.close.to_string(),
        volume: c.volume.to_string(),
        quote_volume: c.quote_volume.to_string(),
        trades: c.trades,
        closed: c.closed,
    }
}

/// Proto candle → domain.
pub fn candle_from_pb(c: &pb::Candle) -> Result<Candle, Status> {
    Ok(Candle {
        symbol: symbol_from_pb("symbol", &c.symbol)?,
        interval: interval_from_pb(c.interval)?,
        open_time_ms: c.open_time_ms,
        close_time_ms: c.close_time_ms,
        open: decimal_from_pb("open", &c.open)?,
        high: decimal_from_pb("high", &c.high)?,
        low: decimal_from_pb("low", &c.low)?,
        close: decimal_from_pb("close", &c.close)?,
        volume: decimal_from_pb("volume", &c.volume)?,
        quote_volume: decimal_from_pb("quote_volume", &c.quote_volume)?,
        trades: c.trades,
        closed: c.closed,
    })
}

/// Domain trade → proto.
pub fn trade_to_pb(t: &Trade) -> pb::Trade {
    pb::Trade {
        symbol: t.symbol.to_string(),
        trade_id: t.trade_id,
        price: t.price.to_string(),
        qty: t.qty.to_string(),
        ts_ms: t.ts_ms,
        buyer_is_maker: t.buyer_is_maker,
    }
}

/// Proto trade → domain.
pub fn trade_from_pb(t: &pb::Trade) -> Result<Trade, Status> {
    Ok(Trade {
        symbol: symbol_from_pb("symbol", &t.symbol)?,
        trade_id: t.trade_id,
        price: decimal_from_pb("price", &t.price)?,
        qty: decimal_from_pb("qty", &t.qty)?,
        ts_ms: t.ts_ms,
        buyer_is_maker: t.buyer_is_maker,
    })
}

/// Domain top of book → proto.
pub fn tob_to_pb(t: &TopOfBook) -> pb::TopOfBook {
    pb::TopOfBook {
        symbol: t.symbol.to_string(),
        bid_price: t.bid.price.to_string(),
        bid_qty: t.bid.qty.to_string(),
        ask_price: t.ask.price.to_string(),
        ask_qty: t.ask.qty.to_string(),
        ts_ms: t.ts_ms,
    }
}

/// Proto top of book → domain.
pub fn tob_from_pb(t: &pb::TopOfBook) -> Result<TopOfBook, Status> {
    Ok(TopOfBook {
        symbol: symbol_from_pb("symbol", &t.symbol)?,
        bid: BookLevel {
            price: decimal_from_pb("bid_price", &t.bid_price)?,
            qty: decimal_from_pb("bid_qty", &t.bid_qty)?,
        },
        ask: BookLevel {
            price: decimal_from_pb("ask_price", &t.ask_price)?,
            qty: decimal_from_pb("ask_qty", &t.ask_qty)?,
        },
        ts_ms: t.ts_ms,
    })
}

/// Domain signal → proto.
pub fn signal_to_pb(s: &Signal) -> pb::Signal {
    let size = match &s.size {
        SignalSize::BaseQty(q) => pb::signal::Size::BaseQty(q.to_string()),
        SignalSize::QuoteAmount(a) => pb::signal::Size::QuoteAmount(a.to_string()),
        SignalSize::ClosePosition => pb::signal::Size::ClosePosition(true),
    };
    pb::Signal {
        strategy_id: s.strategy_id.to_string(),
        symbol: s.symbol.to_string(),
        side: side_to_pb(s.side).into(),
        size: Some(size),
        limit_price: s.limit_price.map(|p| p.to_string()),
        urgency: urgency_to_pb(s.urgency).into(),
        reason: s.reason.clone(),
        ts_ms: s.ts_ms,
    }
}

/// Proto signal → domain.
pub fn signal_from_pb(s: &pb::Signal) -> Result<Signal, Status> {
    let size = match &s.size {
        Some(pb::signal::Size::BaseQty(q)) => SignalSize::BaseQty(decimal_from_pb("base_qty", q)?),
        Some(pb::signal::Size::QuoteAmount(a)) => {
            SignalSize::QuoteAmount(decimal_from_pb("quote_amount", a)?)
        }
        Some(pb::signal::Size::ClosePosition(true)) => SignalSize::ClosePosition,
        _ => return Err(Status::invalid_argument("invalid signal size")),
    };
    Ok(Signal {
        strategy_id: strategy_id_from_pb("strategy_id", &s.strategy_id)?,
        symbol: symbol_from_pb("symbol", &s.symbol)?,
        side: side_from_pb(s.side)?,
        size,
        limit_price: opt_decimal_from_pb("limit_price", s.limit_price.as_ref())?,
        urgency: urgency_from_pb(s.urgency)?,
        reason: s.reason.clone(),
        ts_ms: s.ts_ms,
    })
}

/// Proto risk limits → domain, validated (`RiskLimits::validate`).
pub fn risk_limits_from_pb(r: &pb::RiskLimits) -> Result<RiskLimits, Status> {
    let limits = RiskLimits {
        max_order_quote: decimal_from_pb("risk_limits.max_order_quote", &r.max_order_quote)?,
        max_position_quote: decimal_from_pb(
            "risk_limits.max_position_quote",
            &r.max_position_quote,
        )?,
        max_daily_loss_quote: decimal_from_pb(
            "risk_limits.max_daily_loss_quote",
            &r.max_daily_loss_quote,
        )?,
        max_drawdown_pct: decimal_from_pb("risk_limits.max_drawdown_pct", &r.max_drawdown_pct)?,
        max_open_orders: r.max_open_orders,
    };
    limits
        .validate()
        .map_err(|e| Status::invalid_argument(format!("invalid risk_limits: {e}")))?;
    Ok(limits)
}

/// Domain risk limits → proto.
pub fn risk_limits_to_pb(r: &RiskLimits) -> pb::RiskLimits {
    pb::RiskLimits {
        max_order_quote: r.max_order_quote.to_string(),
        max_position_quote: r.max_position_quote.to_string(),
        max_daily_loss_quote: r.max_daily_loss_quote.to_string(),
        max_drawdown_pct: r.max_drawdown_pct.to_string(),
        max_open_orders: r.max_open_orders,
    }
}

/// Domain backtest metrics → proto.
pub fn metrics_to_pb(m: &BacktestMetrics) -> pb::BacktestMetrics {
    pb::BacktestMetrics {
        initial_equity: m.initial_equity.to_string(),
        final_equity: m.final_equity.to_string(),
        total_return_pct: m.total_return_pct.to_string(),
        buy_hold_return_pct: m.buy_hold_return_pct.to_string(),
        max_drawdown_pct: m.max_drawdown_pct.to_string(),
        sharpe_ratio: m.sharpe_ratio.to_string(),
        num_trades: m.num_trades,
        win_rate_pct: m.win_rate_pct.to_string(),
        fees_paid: m.fees_paid.to_string(),
        exposure_pct: m.exposure_pct.to_string(),
    }
}

/// Domain engine event → proto, stamped with `run_id`.
pub fn event_to_pb(run_id: &str, e: &EngineEvent) -> pb::EngineEvent {
    use pb::engine_event::Event;
    let event = match &e.payload {
        EventPayload::OrderUpdate(o) => Event::OrderUpdate(order_to_pb(o)),
        EventPayload::Fill(f) => Event::Fill(fill_to_pb(f)),
        EventPayload::Position(p) => Event::Position(position_to_pb(p)),
        EventPayload::StrategyStatus {
            strategy_id,
            state,
            message,
        } => Event::StrategyStatus(pb::StrategyStatus {
            strategy_id: strategy_id.to_string(),
            state: strategy_state_to_pb(*state).into(),
            message: message.clone(),
        }),
        EventPayload::Signal(s) => Event::Signal(signal_to_pb(s)),
        EventPayload::RiskRejected {
            strategy_id,
            signal,
            reason,
        } => Event::RiskRejected(pb::RiskRejected {
            strategy_id: strategy_id.to_string(),
            signal: Some(signal_to_pb(signal)),
            reason: reason.clone(),
        }),
        EventPayload::Halted {
            reason,
            canceled_orders,
        } => Event::Halted(pb::Halted {
            reason: reason.clone(),
            canceled_orders: *canceled_orders,
        }),
        EventPayload::Resumed { reason } => Event::Resumed(pb::Resumed {
            reason: reason.clone(),
        }),
    };
    pb::EngineEvent {
        engine_run_id: run_id.to_string(),
        seq: e.seq,
        ts_ms: e.ts_ms,
        event: Some(event),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use tonic::Code;

    fn sid() -> StrategyId {
        "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".parse().unwrap()
    }
    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    macro_rules! check_enum {
        ($to:ident, $from:ident, $vals:expr) => {{
            for v in $vals {
                assert_eq!($from($to(v) as i32).unwrap(), v);
            }
            assert_eq!($from(0).unwrap_err().code(), Code::InvalidArgument);
            assert_eq!($from(99).unwrap_err().code(), Code::InvalidArgument);
        }};
    }

    #[test]
    fn enums_round_trip_and_reject_unspecified() {
        check_enum!(side_to_pb, side_from_pb, [Side::Buy, Side::Sell]);
        check_enum!(
            mode_to_pb,
            mode_from_pb,
            [Mode::Backtest, Mode::Paper, Mode::Live]
        );
        check_enum!(
            order_type_to_pb,
            order_type_from_pb,
            [OrderType::Limit, OrderType::LimitMaker, OrderType::Market]
        );
        check_enum!(
            time_in_force_to_pb,
            time_in_force_from_pb,
            [TimeInForce::Gtc, TimeInForce::Ioc, TimeInForce::Fok]
        );
        check_enum!(
            order_status_to_pb,
            order_status_from_pb,
            [
                OrderStatus::PendingNew,
                OrderStatus::New,
                OrderStatus::PartiallyFilled,
                OrderStatus::Filled,
                OrderStatus::Canceled,
                OrderStatus::Rejected,
                OrderStatus::Expired
            ]
        );
        check_enum!(
            liquidity_to_pb,
            liquidity_from_pb,
            [Liquidity::Maker, Liquidity::Taker]
        );
        check_enum!(interval_to_pb, interval_from_pb, Interval::ALL);
        check_enum!(
            strategy_kind_to_pb,
            strategy_kind_from_pb,
            [
                StrategyKind::Dca,
                StrategyKind::EmaCrossRsi,
                StrategyKind::Ml,
                StrategyKind::TrendVol
            ]
        );
        check_enum!(
            strategy_state_to_pb,
            strategy_state_from_pb,
            [
                StrategyState::Stopped,
                StrategyState::Starting,
                StrategyState::Running,
                StrategyState::Stopping,
                StrategyState::Error
            ]
        );
        check_enum!(
            urgency_to_pb,
            urgency_from_pb,
            [Urgency::Passive, Urgency::Urgent]
        );
    }

    #[test]
    fn proto_enum_names_match_c1() {
        // Proto name minus prefix, lowercased == C1 string.
        for i in Interval::ALL {
            let name = interval_to_pb(i)
                .as_str_name()
                .trim_start_matches("INTERVAL_")
                .to_lowercase();
            assert_eq!(name, i.as_str());
        }
        assert_eq!(
            order_type_to_pb(OrderType::LimitMaker).as_str_name(),
            "ORDER_TYPE_LIMIT_MAKER"
        );
    }

    #[test]
    fn decimal_parsing() {
        assert_eq!(
            decimal_from_pb("x", "0.00100000").unwrap().to_string(),
            "0.00100000"
        );
        assert_eq!(decimal_from_pb("x", "-12.3").unwrap(), dec!(-12.3));
        let e = decimal_from_pb("max_order_quote", "abc").unwrap_err();
        assert_eq!(e.code(), Code::InvalidArgument);
        assert!(e.message().contains("max_order_quote"));
        assert!(decimal_from_pb("x", "").is_err());
        assert!(decimal_from_pb("x", "1e5").is_err());
    }

    fn order() -> Order {
        Order {
            client_order_id: ClientOrderId::parse("mb-abc_1").unwrap(),
            exchange_order_id: Some("42".into()),
            strategy_id: Some(sid()),
            symbol: btc(),
            side: Side::Buy,
            order_type: OrderType::LimitMaker,
            time_in_force: TimeInForce::Gtc,
            price: Some(dec!(64250.50)),
            qty: dec!(0.00100000),
            filled_qty: dec!(0),
            avg_fill_price: None,
            status: OrderStatus::New,
            mode: Mode::Paper,
            reject_reason: None,
            created_ms: 1,
            updated_ms: 2,
        }
    }

    #[test]
    fn order_round_trip() {
        let o = order();
        let p = order_to_pb(&o);
        assert_eq!(p.price.as_deref(), Some("64250.50"));
        assert_eq!(p.qty, "0.00100000");
        assert_eq!(order_from_pb(&p).unwrap(), o);
        let mut bad = p.clone();
        bad.status = 0;
        assert_eq!(
            order_from_pb(&bad).unwrap_err().code(),
            Code::InvalidArgument
        );
    }

    #[test]
    fn fill_round_trip() {
        let f = Fill {
            fill_id: "1".into(),
            client_order_id: ClientOrderId::parse("mb1").unwrap(),
            strategy_id: None,
            symbol: btc(),
            side: Side::Sell,
            price: dec!(100.5),
            qty: dec!(2),
            fee: dec!(0.201),
            fee_asset: "USDT".into(),
            liquidity: Liquidity::Maker,
            mode: Mode::Paper,
            ts_ms: 9,
        };
        let p = fill_to_pb(&f);
        assert_eq!(p.fee, "0.201");
        assert_eq!(fill_from_pb(&p).unwrap(), f);
    }

    #[test]
    fn position_round_trip_and_validation() {
        let pos = Position {
            strategy_id: sid(),
            symbol: btc(),
            qty: dec!(0.5),
            avg_entry_price: dec!(60000),
            realized_pnl: dec!(-1.25),
            fees_paid_quote: dec!(3),
            other_fees: [("BNB".to_string(), dec!(0.0042))].into_iter().collect(),
            updated_ms: 7,
        };
        let p = position_to_pb(&pos);
        assert_eq!(p.other_fees.get("BNB").map(String::as_str), Some("0.0042"));
        assert_eq!(position_from_pb(&p).unwrap(), pos);
        let mut neg = p.clone();
        neg.qty = "-1".into();
        assert_eq!(
            position_from_pb(&neg).unwrap_err().code(),
            Code::InvalidArgument
        );
        let mut bad_fee = p.clone();
        bad_fee.other_fees.insert("BNB".into(), "x".into());
        assert!(position_from_pb(&bad_fee).is_err());
        let mut bad = p;
        bad.strategy_id = "nope".into();
        assert!(position_from_pb(&bad).is_err());
    }

    #[test]
    fn market_round_trips() {
        let c = Candle {
            symbol: btc(),
            interval: Interval::H1,
            open_time_ms: 0,
            close_time_ms: 3_599_999,
            open: dec!(1),
            high: dec!(2),
            low: dec!(0.5),
            close: dec!(1.5),
            volume: dec!(10),
            quote_volume: dec!(15),
            trades: 3,
            closed: true,
        };
        assert_eq!(candle_from_pb(&candle_to_pb(&c)).unwrap(), c);
        let t = Trade {
            symbol: btc(),
            trade_id: 5,
            price: dec!(100),
            qty: dec!(0.1),
            ts_ms: 4,
            buyer_is_maker: true,
        };
        assert_eq!(trade_from_pb(&trade_to_pb(&t)).unwrap(), t);
        let tob = TopOfBook {
            symbol: btc(),
            bid: BookLevel {
                price: dec!(99),
                qty: dec!(1),
            },
            ask: BookLevel {
                price: dec!(101),
                qty: dec!(2),
            },
            ts_ms: 3,
        };
        assert_eq!(tob_from_pb(&tob_to_pb(&tob)).unwrap(), tob);
    }

    #[test]
    fn signal_round_trip_all_sizes() {
        for size in [
            SignalSize::BaseQty(dec!(0.01)),
            SignalSize::QuoteAmount(dec!(100)),
            SignalSize::ClosePosition,
        ] {
            let s = Signal {
                strategy_id: sid(),
                symbol: btc(),
                side: Side::Buy,
                size,
                limit_price: Some(dec!(99.5)),
                urgency: Urgency::Passive,
                reason: "r".into(),
                ts_ms: 1,
            };
            assert_eq!(signal_from_pb(&signal_to_pb(&s)).unwrap(), s);
        }
        let mut p = signal_to_pb(&Signal {
            strategy_id: sid(),
            symbol: btc(),
            side: Side::Sell,
            size: SignalSize::ClosePosition,
            limit_price: None,
            urgency: Urgency::Urgent,
            reason: String::new(),
            ts_ms: 0,
        });
        p.size = None;
        assert!(signal_from_pb(&p).is_err());
    }

    #[test]
    fn risk_limits_round_trip_and_validate() {
        let r = RiskLimits {
            max_order_quote: dec!(100),
            max_position_quote: dec!(1000),
            max_daily_loss_quote: dec!(50),
            max_drawdown_pct: dec!(20),
            max_open_orders: 3,
        };
        assert_eq!(risk_limits_from_pb(&risk_limits_to_pb(&r)).unwrap(), r);
        let mut bad = risk_limits_to_pb(&r);
        bad.max_open_orders = 0;
        assert_eq!(
            risk_limits_from_pb(&bad).unwrap_err().code(),
            Code::InvalidArgument
        );
        let mut bad = risk_limits_to_pb(&r);
        bad.max_order_quote = "x".into();
        assert!(risk_limits_from_pb(&bad)
            .unwrap_err()
            .message()
            .contains("max_order_quote"));
    }

    #[test]
    fn metrics_and_events() {
        let m = BacktestMetrics {
            initial_equity: dec!(1000),
            final_equity: dec!(1100.5),
            total_return_pct: dec!(10.05),
            buy_hold_return_pct: dec!(-3),
            max_drawdown_pct: dec!(4.2),
            sharpe_ratio: dec!(1.1),
            num_trades: 7,
            win_rate_pct: dec!(57.14),
            fees_paid: dec!(2.5),
            exposure_pct: dec!(33),
        };
        let p = metrics_to_pb(&m);
        assert_eq!(p.final_equity, "1100.5");
        assert_eq!(p.buy_hold_return_pct, "-3");
        assert_eq!(p.num_trades, 7);

        let e = EngineEvent {
            seq: 3,
            ts_ms: 10,
            payload: EventPayload::Halted {
                reason: "manual".into(),
                canceled_orders: 2,
            },
        };
        let p = event_to_pb("run", &e);
        assert_eq!((p.engine_run_id.as_str(), p.seq, p.ts_ms), ("run", 3, 10));
        assert!(matches!(
            p.event,
            Some(pb::engine_event::Event::Halted(pb::Halted {
                canceled_orders: 2,
                ..
            }))
        ));
        let e = EngineEvent {
            seq: 4,
            ts_ms: 11,
            payload: EventPayload::StrategyStatus {
                strategy_id: sid(),
                state: StrategyState::Running,
                message: None,
            },
        };
        match event_to_pb("run", &e).event {
            Some(pb::engine_event::Event::StrategyStatus(s)) => {
                assert_eq!(
                    strategy_state_from_pb(s.state).unwrap(),
                    StrategyState::Running
                );
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn ids() {
        assert!(symbol_from_pb("symbol", "btc-usdt").is_err());
        assert_eq!(
            symbol_from_pb("symbol", "ETHUSDT").unwrap().to_string(),
            "ETHUSDT"
        );
        assert!(strategy_id_from_pb("strategy_id", "").is_err());
        assert_eq!(
            strategy_id_from_pb("strategy_id", &sid().to_string()).unwrap(),
            sid()
        );
    }
}
