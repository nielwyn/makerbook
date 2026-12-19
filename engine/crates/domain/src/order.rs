//! Orders, fills and their vocabulary.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Decimal, DomainError, Price, Qty, StrategyId, Symbol, TsMs};

/// Order side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// Buy the base asset.
    Buy,
    /// Sell the base asset.
    Sell,
}

vocab_enum!(Side, "side", { Buy => "buy", Sell => "sell" });

impl Side {
    /// The other side.
    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }
}

/// Execution mode.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Historical replay.
    Backtest,
    /// Simulated fills against the live book (the default).
    #[default]
    Paper,
    /// Real orders (testnet only in this plan).
    Live,
}

vocab_enum!(Mode, "mode", { Backtest => "backtest", Paper => "paper", Live => "live" });

/// Order type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderType {
    /// Limit order (may take liquidity).
    Limit,
    /// Post-only limit order (maker or rejected).
    LimitMaker,
    /// Market order.
    Market,
}

vocab_enum!(OrderType, "order_type", {
    Limit => "limit",
    LimitMaker => "limit_maker",
    Market => "market",
});

/// Time in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeInForce {
    /// Good till canceled.
    Gtc,
    /// Immediate or cancel.
    Ioc,
    /// Fill or kill.
    Fok,
}

vocab_enum!(TimeInForce, "time_in_force", { Gtc => "gtc", Ioc => "ioc", Fok => "fok" });

/// Order lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    /// Sent, not yet acknowledged.
    PendingNew,
    /// Acknowledged and resting.
    New,
    /// Partly filled and still open.
    PartiallyFilled,
    /// Completely filled (terminal).
    Filled,
    /// Canceled (terminal).
    Canceled,
    /// Rejected (terminal).
    Rejected,
    /// Expired (terminal).
    Expired,
}

vocab_enum!(OrderStatus, "order_status", {
    PendingNew => "pending_new",
    New => "new",
    PartiallyFilled => "partially_filled",
    Filled => "filled",
    Canceled => "canceled",
    Rejected => "rejected",
    Expired => "expired",
});

impl OrderStatus {
    /// `pending_new`, `new` or `partially_filled`.
    pub fn is_open(self) -> bool {
        matches!(
            self,
            OrderStatus::PendingNew | OrderStatus::New | OrderStatus::PartiallyFilled
        )
    }

    /// `filled`, `canceled`, `rejected` or `expired`.
    pub fn is_terminal(self) -> bool {
        !self.is_open()
    }

    /// The §C1 order-status transition table.
    pub fn can_transition_to(self, next: OrderStatus) -> bool {
        use OrderStatus::*;
        match self {
            PendingNew => matches!(
                next,
                New | PartiallyFilled | Filled | Canceled | Rejected | Expired
            ),
            New | PartiallyFilled => matches!(next, PartiallyFilled | Filled | Canceled | Expired),
            Filled | Canceled | Rejected | Expired => false,
        }
    }
}

/// Liquidity flag of a fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Liquidity {
    /// Added liquidity (resting order).
    Maker,
    /// Removed liquidity.
    Taker,
}

vocab_enum!(Liquidity, "liquidity", { Maker => "maker", Taker => "taker" });

/// Matches ^[A-Za-z0-9_-]{1,36}$. Serializes as a plain string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientOrderId(String);

impl ClientOrderId {
    /// Validates `s` against ^[A-Za-z0-9_-]{1,36}$.
    pub fn parse(s: &str) -> Result<Self, DomainError> {
        let ok = (1..=36).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if ok {
            Ok(ClientOrderId(s.to_string()))
        } else {
            Err(DomainError::InvalidClientOrderId(s.to_string()))
        }
    }

    /// "mb" + UUIDv7 in simple (32 hex) form = 34 chars. Paper and live.
    pub fn new_random() -> Self {
        ClientOrderId(format!("mb{}", uuid::Uuid::now_v7().simple()))
    }

    /// "bt-" + first 16 hex chars of strategy_id (simple form) + "-" + seq as 16 lowercase hex digits
    /// = 36 chars. Backtests only (reproducible output).
    pub fn deterministic(strategy_id: StrategyId, seq: u64) -> Self {
        let prefix: String = strategy_id
            .0
            .simple()
            .to_string()
            .chars()
            .take(16)
            .collect();
        ClientOrderId(format!("bt-{prefix}-{seq:016x}"))
    }

    /// The id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ClientOrderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ClientOrderId {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ClientOrderId::parse(s)
    }
}

impl Serialize for ClientOrderId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ClientOrderId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        ClientOrderId::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// A request to place an order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderRequest {
    /// Caller-assigned id.
    pub client_order_id: ClientOrderId,
    /// Strategy that caused the order, if any.
    pub strategy_id: Option<StrategyId>,
    /// Symbol to trade.
    pub symbol: Symbol,
    /// Buy or sell.
    pub side: Side,
    /// Order type.
    pub order_type: OrderType,
    /// Time in force.
    pub time_in_force: TimeInForce,
    /// Quantity in the base asset.
    pub qty: Qty,
    /// Limit price; None only for Market.
    pub price: Option<Price>,
    /// Execution mode.
    pub mode: Mode,
    /// Time the request was created.
    pub ts_ms: TsMs,
}

/// The state of an order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    /// Caller-assigned id.
    pub client_order_id: ClientOrderId,
    /// Exchange-assigned id, once known.
    pub exchange_order_id: Option<String>,
    /// Strategy that caused the order, if any.
    pub strategy_id: Option<StrategyId>,
    /// Symbol traded.
    pub symbol: Symbol,
    /// Buy or sell.
    pub side: Side,
    /// Order type.
    pub order_type: OrderType,
    /// Time in force.
    pub time_in_force: TimeInForce,
    /// Limit price; None only for Market.
    pub price: Option<Price>,
    /// Ordered quantity.
    pub qty: Qty,
    /// Quantity filled so far.
    pub filled_qty: Qty,
    /// Volume-weighted average fill price, once filled at all.
    pub avg_fill_price: Option<Price>,
    /// Current status.
    pub status: OrderStatus,
    /// Execution mode.
    pub mode: Mode,
    /// Reason for rejection, if rejected.
    pub reject_reason: Option<String>,
    /// Creation time.
    pub created_ms: TsMs,
    /// Last update time.
    pub updated_ms: TsMs,
}

/// One execution of an order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fill {
    /// Unique per client_order_id: exchange trade id (live) or `"<n>"` (paper/backtest).
    pub fill_id: String,
    /// The order this fill belongs to.
    pub client_order_id: ClientOrderId,
    /// Strategy that caused the order, if any.
    pub strategy_id: Option<StrategyId>,
    /// Symbol traded.
    pub symbol: Symbol,
    /// Buy or sell.
    pub side: Side,
    /// Execution price.
    pub price: Price,
    /// Executed quantity.
    pub qty: Qty,
    /// Fee charged, in `fee_asset`.
    pub fee: Decimal,
    /// Fee asset, e.g. "USDT"; paper and backtest always charge in the quote asset.
    pub fee_asset: String,
    /// Maker or taker.
    pub liquidity: Liquidity,
    /// Execution mode.
    pub mode: Mode,
    /// Execution time.
    pub ts_ms: TsMs,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::check_vocab;
    use rust_decimal_macros::dec;

    fn valid_id(s: &str) -> bool {
        (1..=36).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }

    #[test]
    fn vocabularies() {
        check_vocab(Side::TEST_ALL, Side::as_str, "side");
        check_vocab(Mode::TEST_ALL, Mode::as_str, "mode");
        check_vocab(OrderType::TEST_ALL, OrderType::as_str, "order_type");
        check_vocab(TimeInForce::TEST_ALL, TimeInForce::as_str, "time_in_force");
        check_vocab(OrderStatus::TEST_ALL, OrderStatus::as_str, "order_status");
        check_vocab(Liquidity::TEST_ALL, Liquidity::as_str, "liquidity");
    }

    #[test]
    fn side_opposite_and_mode_default() {
        assert_eq!(Side::Buy.opposite(), Side::Sell);
        assert_eq!(Side::Sell.opposite(), Side::Buy);
        assert_eq!(Mode::default(), Mode::Paper);
    }

    #[test]
    fn order_status_transitions() {
        use OrderStatus::*;
        let allowed: &[(OrderStatus, &[OrderStatus])] = &[
            (
                PendingNew,
                &[New, PartiallyFilled, Filled, Canceled, Rejected, Expired],
            ),
            (New, &[PartiallyFilled, Filled, Canceled, Expired]),
            (
                PartiallyFilled,
                &[PartiallyFilled, Filled, Canceled, Expired],
            ),
            (Filled, &[]),
            (Canceled, &[]),
            (Rejected, &[]),
            (Expired, &[]),
        ];
        for &(from, tos) in allowed {
            for &to in OrderStatus::TEST_ALL {
                assert_eq!(
                    from.can_transition_to(to),
                    tos.contains(&to),
                    "{from} -> {to}"
                );
            }
        }
        // Explicit forbidden samples.
        assert!(!New.can_transition_to(PendingNew));
        assert!(!New.can_transition_to(Rejected));
        assert!(!New.can_transition_to(New));
        assert!(!PendingNew.can_transition_to(PendingNew));
        assert!(!Filled.can_transition_to(Canceled));
    }

    #[test]
    fn open_and_terminal() {
        use OrderStatus::*;
        for s in [PendingNew, New, PartiallyFilled] {
            assert!(s.is_open() && !s.is_terminal());
        }
        for s in [Filled, Canceled, Rejected, Expired] {
            assert!(!s.is_open() && s.is_terminal());
        }
    }

    #[test]
    fn client_order_id_formats() {
        let r = ClientOrderId::new_random();
        assert_eq!(r.as_str().len(), 34);
        assert!(r.as_str().starts_with("mb"));
        assert!(valid_id(r.as_str()));
        assert_ne!(r, ClientOrderId::new_random());

        let sid = StrategyId(uuid::Uuid::parse_str("0123456789abcdef0123456789abcdef").unwrap());
        let d = ClientOrderId::deterministic(sid, 1);
        assert_eq!(d.as_str(), "bt-0123456789abcdef-0000000000000001");
        assert_eq!(d.as_str().len(), 36);
        assert!(valid_id(d.as_str()));
        assert_eq!(d, ClientOrderId::deterministic(sid, 1));
        assert_ne!(d, ClientOrderId::deterministic(sid, 2));
        let big = ClientOrderId::deterministic(sid, u64::MAX);
        assert_eq!(big.as_str().len(), 36);
        assert!(ClientOrderId::parse(big.as_str()).is_ok());
    }

    #[test]
    fn client_order_id_parse() {
        assert!(ClientOrderId::parse("abc_DEF-123").is_ok());
        assert!(ClientOrderId::parse(&"a".repeat(36)).is_ok());
        assert!(matches!(
            ClientOrderId::parse(&"a".repeat(37)),
            Err(DomainError::InvalidClientOrderId(_))
        ));
        assert!(ClientOrderId::parse("a b").is_err());
        assert!(ClientOrderId::parse("").is_err());
        let id: ClientOrderId = "x1".parse().unwrap();
        assert_eq!(id.to_string(), "x1");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"x1\"");
        assert!(serde_json::from_str::<ClientOrderId>("\"a b\"").is_err());
    }

    fn sample_order() -> Order {
        Order {
            client_order_id: ClientOrderId::parse("mb1").unwrap(),
            exchange_order_id: Some("42".into()),
            strategy_id: Some(StrategyId(uuid::Uuid::nil())),
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            side: Side::Buy,
            order_type: OrderType::LimitMaker,
            time_in_force: TimeInForce::Gtc,
            price: Some(dec!(64250.5)),
            qty: dec!(0.001),
            filled_qty: dec!(0),
            avg_fill_price: None,
            status: OrderStatus::New,
            mode: Mode::Paper,
            reject_reason: None,
            created_ms: 1,
            updated_ms: 2,
        }
    }

    fn sample_fill() -> Fill {
        Fill {
            fill_id: "1".into(),
            client_order_id: ClientOrderId::parse("mb1").unwrap(),
            strategy_id: None,
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            side: Side::Sell,
            price: dec!(64250.5),
            qty: dec!(0.001),
            fee: dec!(0.0642505),
            fee_asset: "USDT".into(),
            liquidity: Liquidity::Maker,
            mode: Mode::Live,
            ts_ms: 3,
        }
    }

    #[test]
    fn serde_round_trips() {
        let o = sample_order();
        let j = serde_json::to_value(&o).unwrap();
        assert_eq!(j["price"], "64250.5");
        assert_eq!(j["qty"], "0.001");
        assert_eq!(j["symbol"], "BTCUSDT");
        assert_eq!(j["order_type"], "limit_maker");
        assert_eq!(serde_json::from_value::<Order>(j).unwrap(), o);

        let f = sample_fill();
        let j = serde_json::to_value(&f).unwrap();
        assert_eq!(j["fee"], "0.0642505");
        assert_eq!(serde_json::from_value::<Fill>(j).unwrap(), f);

        let r = OrderRequest {
            client_order_id: o.client_order_id.clone(),
            strategy_id: None,
            symbol: o.symbol.clone(),
            side: Side::Buy,
            order_type: OrderType::Market,
            time_in_force: TimeInForce::Ioc,
            qty: dec!(1),
            price: None,
            mode: Mode::Backtest,
            ts_ms: 0,
        };
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<OrderRequest>(&s).unwrap(), r);
    }
}
