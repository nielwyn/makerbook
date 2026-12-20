//! Pure parsers for Binance payloads (public market data and testnet trading). No I/O, no clock.

use std::str::FromStr;

use makerbook_domain::{
    Balance, BookLevel, BookSnapshot, Candle, ClientOrderId, Decimal, DepthUpdate, ExchangeError,
    Fill, Interval, Liquidity, MarketEvent, Mode, Order, OrderStatus, OrderType, Price, Qty, Side,
    Symbol, SymbolFilters, SymbolRules, TimeInForce, Trade, TsMs,
};
use serde::Deserialize;
use serde_json::Value;

fn decode<E: std::fmt::Display>(what: &str) -> impl FnOnce(E) -> ExchangeError + '_ {
    move |e| ExchangeError::Decode(format!("{what}: {e}"))
}

fn dec(field: &str, s: &str) -> Result<Decimal, ExchangeError> {
    Decimal::from_str_exact(s).map_err(|e| ExchangeError::Decode(format!("{field} {s:?}: {e}")))
}

fn symbol(s: &str) -> Result<Symbol, ExchangeError> {
    Symbol::parse(s).map_err(decode("symbol"))
}

fn levels(field: &str, raw: &[[String; 2]]) -> Result<Vec<BookLevel>, ExchangeError> {
    raw.iter()
        .map(|[p, q]| {
            Ok(BookLevel {
                price: dec(field, p)?,
                qty: dec(field, q)?,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct WsTrade {
    #[serde(rename = "s")]
    symbol: String,
    #[serde(rename = "t")]
    trade_id: u64,
    #[serde(rename = "p")]
    price: String,
    #[serde(rename = "q")]
    qty: String,
    #[serde(rename = "T")]
    trade_time: i64,
    #[serde(rename = "m")]
    buyer_is_maker: bool,
}

#[derive(Deserialize)]
struct WsDepth {
    #[serde(rename = "E")]
    event_time: i64,
    #[serde(rename = "s")]
    symbol: String,
    #[serde(rename = "U")]
    first: u64,
    #[serde(rename = "u")]
    last: u64,
    #[serde(rename = "b")]
    bids: Vec<[String; 2]>,
    #[serde(rename = "a")]
    asks: Vec<[String; 2]>,
}

#[derive(Deserialize)]
struct WsKlineEvent {
    #[serde(rename = "k")]
    k: WsKline,
}

#[derive(Deserialize)]
struct WsKline {
    #[serde(rename = "t")]
    open_time: i64,
    #[serde(rename = "T")]
    close_time: i64,
    #[serde(rename = "s")]
    symbol: String,
    #[serde(rename = "i")]
    interval: String,
    #[serde(rename = "o")]
    open: String,
    #[serde(rename = "c")]
    close: String,
    #[serde(rename = "h")]
    high: String,
    #[serde(rename = "l")]
    low: String,
    #[serde(rename = "v")]
    volume: String,
    #[serde(rename = "n")]
    trades: u64,
    #[serde(rename = "x")]
    closed: bool,
    #[serde(rename = "q")]
    quote_volume: String,
}

/// Whether `text` is a `serverShutdown` event (raw, combined-stream `data` or WS-API `event`
/// wrapper). Binance sends it before closing the connection for maintenance; the client must
/// reconnect as soon as possible, so it is treated as a disconnect.
pub fn is_server_shutdown(text: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let ev = v.get("data").or_else(|| v.get("event")).unwrap_or(&v);
    ev.get("e").and_then(Value::as_str) == Some("serverShutdown")
}

/// Parses one WebSocket text frame, combined (`{"stream":..,"data":..}`) or raw.
/// `Ok(None)` = ignorable (subscription acks, unknown event types).
pub fn parse_stream_message(text: &str) -> Result<Option<MarketEvent>, ExchangeError> {
    let mut v: Value = serde_json::from_str(text).map_err(decode("stream message"))?;
    if let Some(data) = v.get_mut("data") {
        v = data.take();
    }
    let Some(kind) = v.get("e").and_then(Value::as_str) else {
        if v.get("result").is_some() || v.get("id").is_some() {
            return Ok(None);
        }
        return Err(ExchangeError::Decode(
            "stream message without event type".into(),
        ));
    };
    match kind {
        "trade" => {
            let t: WsTrade = serde_json::from_value(v).map_err(decode("trade"))?;
            Ok(Some(MarketEvent::Trade(Trade {
                symbol: symbol(&t.symbol)?,
                trade_id: t.trade_id,
                price: dec("price", &t.price)?,
                qty: dec("qty", &t.qty)?,
                ts_ms: t.trade_time,
                buyer_is_maker: t.buyer_is_maker,
            })))
        }
        "depthUpdate" => {
            let d: WsDepth = serde_json::from_value(v).map_err(decode("depthUpdate"))?;
            Ok(Some(MarketEvent::Depth(DepthUpdate {
                symbol: symbol(&d.symbol)?,
                first_update_id: d.first,
                final_update_id: d.last,
                bids: levels("bid", &d.bids)?,
                asks: levels("ask", &d.asks)?,
                ts_ms: d.event_time,
            })))
        }
        "kline" => {
            let WsKlineEvent { k } = serde_json::from_value(v).map_err(decode("kline"))?;
            Ok(Some(MarketEvent::Candle(Candle {
                symbol: symbol(&k.symbol)?,
                interval: Interval::from_str(&k.interval).map_err(decode("interval"))?,
                open_time_ms: k.open_time,
                close_time_ms: k.close_time,
                open: dec("open", &k.open)?,
                high: dec("high", &k.high)?,
                low: dec("low", &k.low)?,
                close: dec("close", &k.close)?,
                volume: dec("volume", &k.volume)?,
                quote_volume: dec("quote_volume", &k.quote_volume)?,
                trades: k.trades,
                closed: k.closed,
            })))
        }
        _ => Ok(None),
    }
}

#[derive(Deserialize)]
struct RestDepth {
    #[serde(rename = "lastUpdateId")]
    last_update_id: u64,
    bids: Vec<[String; 2]>,
    asks: Vec<[String; 2]>,
}

/// Parses a `GET /api/v3/depth` body.
pub fn parse_depth_snapshot(symbol: &Symbol, body: &str) -> Result<BookSnapshot, ExchangeError> {
    let d: RestDepth = serde_json::from_str(body).map_err(decode("depth snapshot"))?;
    Ok(BookSnapshot {
        symbol: symbol.clone(),
        last_update_id: d.last_update_id,
        bids: levels("bid", &d.bids)?,
        asks: levels("ask", &d.asks)?,
    })
}

fn row_i64(row: &[Value], i: usize) -> Result<i64, ExchangeError> {
    row.get(i)
        .and_then(Value::as_i64)
        .ok_or_else(|| ExchangeError::Decode(format!("kline row: field {i} not an integer")))
}

fn row_dec(row: &[Value], i: usize) -> Result<Decimal, ExchangeError> {
    let s = row
        .get(i)
        .and_then(Value::as_str)
        .ok_or_else(|| ExchangeError::Decode(format!("kline row: field {i} not a string")))?;
    dec("kline", s)
}

/// Parses a `GET /api/v3/klines` body. Rows with `close_time_ms >= now_ms` (still forming)
/// are dropped; the rest are returned as closed candles in the given order.
pub fn parse_klines(
    symbol: &Symbol,
    interval: Interval,
    body: &str,
    now_ms: TsMs,
) -> Result<Vec<Candle>, ExchangeError> {
    let rows: Vec<Vec<Value>> = serde_json::from_str(body).map_err(decode("klines"))?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let close_time_ms = row_i64(row, 6)?;
        let trades = row
            .get(8)
            .and_then(Value::as_u64)
            .ok_or_else(|| ExchangeError::Decode("kline row: field 8 not an integer".into()))?;
        let candle = Candle {
            symbol: symbol.clone(),
            interval,
            open_time_ms: row_i64(row, 0)?,
            close_time_ms,
            open: row_dec(row, 1)?,
            high: row_dec(row, 2)?,
            low: row_dec(row, 3)?,
            close: row_dec(row, 4)?,
            volume: row_dec(row, 5)?,
            quote_volume: row_dec(row, 7)?,
            trades,
            closed: true,
        };
        if close_time_ms < now_ms {
            out.push(candle);
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
struct ExchangeInfo {
    symbols: Vec<ExchangeSymbol>,
}

#[derive(Deserialize)]
struct ExchangeSymbol {
    symbol: String,
    #[serde(default)]
    status: String,
    filters: Vec<Value>,
}

fn filter_value<'a>(filters: &'a [Value], kind: &str, field: &str) -> Option<&'a Value> {
    filters
        .iter()
        .find(|f| f.get("filterType").and_then(Value::as_str) == Some(kind))
        .and_then(|f| f.get(field))
}

/// Parses a `GET /api/v3/exchangeInfo` body into `symbol`'s status and extra filters. A zero
/// decimal (Binance's "disabled") or a missing filter is None.
pub fn parse_symbol_filters(symbol: &Symbol, body: &str) -> Result<SymbolFilters, ExchangeError> {
    let info: ExchangeInfo = serde_json::from_str(body).map_err(decode("exchangeInfo"))?;
    let wanted = symbol.to_string();
    let s = info
        .symbols
        .iter()
        .find(|s| s.symbol == wanted)
        .ok_or_else(|| ExchangeError::NotFound(wanted.clone()))?;
    let opt = |kind: &str, field: &str| -> Result<Option<Decimal>, ExchangeError> {
        match filter_field(&s.filters, kind, field) {
            None => Ok(None),
            Some(v) => {
                let d = dec(field, &v)?.normalize();
                Ok((d > Decimal::ZERO).then_some(d))
            }
        }
    };
    let flag = |kind: &str, field: &str| {
        filter_value(&s.filters, kind, field)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let (min_notional, apply_min_to_market) = match opt("NOTIONAL", "minNotional")? {
        Some(m) => (Some(m), flag("NOTIONAL", "applyMinToMarket")),
        None => (
            opt("MIN_NOTIONAL", "minNotional")?,
            flag("MIN_NOTIONAL", "applyToMarket"),
        ),
    };
    let max_num_orders = filter_value(&s.filters, "MAX_NUM_ORDERS", "maxNumOrders")
        .and_then(Value::as_u64)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX));
    Ok(SymbolFilters {
        status: s.status.clone(),
        min_price: opt("PRICE_FILTER", "minPrice")?,
        max_price: opt("PRICE_FILTER", "maxPrice")?,
        max_qty: opt("LOT_SIZE", "maxQty")?,
        market_min_qty: opt("MARKET_LOT_SIZE", "minQty")?,
        market_max_qty: opt("MARKET_LOT_SIZE", "maxQty")?,
        market_step_size: opt("MARKET_LOT_SIZE", "stepSize")?,
        min_notional,
        apply_min_to_market,
        max_notional: opt("NOTIONAL", "maxNotional")?,
        apply_max_to_market: flag("NOTIONAL", "applyMaxToMarket"),
        bid_multiplier_up: opt("PERCENT_PRICE_BY_SIDE", "bidMultiplierUp")?,
        bid_multiplier_down: opt("PERCENT_PRICE_BY_SIDE", "bidMultiplierDown")?,
        ask_multiplier_up: opt("PERCENT_PRICE_BY_SIDE", "askMultiplierUp")?,
        ask_multiplier_down: opt("PERCENT_PRICE_BY_SIDE", "askMultiplierDown")?,
        max_num_orders,
    })
}

fn filter_field(filters: &[Value], kind: &str, field: &str) -> Option<String> {
    filters
        .iter()
        .find(|f| f.get("filterType").and_then(Value::as_str) == Some(kind))
        .and_then(|f| f.get(field))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Parses a `GET /api/v3/exchangeInfo` body into the rules of `symbol`.
pub fn parse_symbol_rules(symbol: &Symbol, body: &str) -> Result<SymbolRules, ExchangeError> {
    let info: ExchangeInfo = serde_json::from_str(body).map_err(decode("exchangeInfo"))?;
    let wanted = symbol.to_string();
    let s = info
        .symbols
        .iter()
        .find(|s| s.symbol == wanted)
        .ok_or_else(|| ExchangeError::NotFound(wanted.clone()))?;
    let need = |kind: &str, field: &str| -> Result<Decimal, ExchangeError> {
        let v = filter_field(&s.filters, kind, field).ok_or_else(|| {
            ExchangeError::Decode(format!("exchangeInfo: missing {kind}.{field}"))
        })?;
        dec(field, &v)
    };
    let tick_size = need("PRICE_FILTER", "tickSize")?;
    let step_size = need("LOT_SIZE", "stepSize")?;
    let min_qty = need("LOT_SIZE", "minQty")?;
    let min_notional = match filter_field(&s.filters, "NOTIONAL", "minNotional") {
        Some(v) => dec("minNotional", &v)?,
        None => need("MIN_NOTIONAL", "minNotional")?,
    };
    SymbolRules::new(
        symbol.clone(),
        tick_size.normalize(),
        step_size.normalize(),
        min_qty.normalize(),
        min_notional.normalize(),
    )
    .map_err(decode("symbol rules"))
}

#[derive(Deserialize)]
struct ApiError {
    code: i64,
    msg: String,
}

/// Binance codes meaning "the request may or may not have been executed" (errors.md:
/// -1006 unexpected response, -1007 timeout waiting for the backend). Whatever the HTTP status,
/// they are an unknown outcome, never a rejection.
pub const UNKNOWN_OUTCOME_CODES: [i64; 2] = [-1006, -1007];

/// Maps a non-success HTTP response: 429/418 → RateLimited, 5xx → Network, -1006/-1007 (any
/// status) → Network (outcome unknown), other 4xx → Rejected (Binance `code`/`msg` when the
/// body has them), anything else → Network.
pub fn map_http_error(status: u16, retry_after_s: Option<u64>, body: &str) -> ExchangeError {
    match status {
        429 | 418 => ExchangeError::RateLimited {
            retry_after_ms: retry_after_s.map(|s| s.saturating_mul(1000)),
        },
        500..=599 => ExchangeError::Network(format!("http {status}")),
        400..=499 => match serde_json::from_str::<ApiError>(body) {
            Ok(e) if UNKNOWN_OUTCOME_CODES.contains(&e.code) => {
                ExchangeError::Network(format!("execution status unknown ({}): {}", e.code, e.msg))
            }
            Ok(e) => ExchangeError::Rejected {
                code: e.code,
                message: e.msg,
            },
            Err(_) => ExchangeError::Rejected {
                code: i64::from(status),
                message: body.chars().take(200).collect(),
            },
        },
        _ => ExchangeError::Network(format!("unexpected http {status}")),
    }
}

// ---------------------------------------------------------------- trading (testnet)

fn order_status(s: &str, executed: Decimal) -> Result<OrderStatus, ExchangeError> {
    Ok(match s {
        "PENDING_NEW" => OrderStatus::PendingNew,
        "NEW" => OrderStatus::New,
        "PARTIALLY_FILLED" => OrderStatus::PartiallyFilled,
        "FILLED" => OrderStatus::Filled,
        "CANCELED" => OrderStatus::Canceled,
        "REJECTED" => OrderStatus::Rejected,
        "EXPIRED" | "EXPIRED_IN_MATCH" => OrderStatus::Expired,
        // Still open on the exchange: keep the previous (open) status.
        "PENDING_CANCEL" if executed > Decimal::ZERO => OrderStatus::PartiallyFilled,
        "PENDING_CANCEL" => OrderStatus::New,
        other => return Err(ExchangeError::Decode(format!("order status {other:?}"))),
    })
}

fn side(s: &str) -> Result<Side, ExchangeError> {
    match s {
        "BUY" => Ok(Side::Buy),
        "SELL" => Ok(Side::Sell),
        other => Err(ExchangeError::Decode(format!("side {other:?}"))),
    }
}

fn order_type(s: &str) -> Result<OrderType, ExchangeError> {
    match s {
        "LIMIT" => Ok(OrderType::Limit),
        "LIMIT_MAKER" => Ok(OrderType::LimitMaker),
        "MARKET" => Ok(OrderType::Market),
        other => Err(ExchangeError::Decode(format!("order type {other:?}"))),
    }
}

fn time_in_force(s: Option<&str>) -> Result<TimeInForce, ExchangeError> {
    match s {
        None | Some("GTC") | Some("") => Ok(TimeInForce::Gtc),
        Some("IOC") => Ok(TimeInForce::Ioc),
        Some("FOK") => Ok(TimeInForce::Fok),
        Some(other) => Err(ExchangeError::Decode(format!("time in force {other:?}"))),
    }
}

fn client_order_id(s: &str) -> Result<ClientOrderId, ExchangeError> {
    ClientOrderId::parse(s).map_err(decode("client order id"))
}

/// cumulative quote / executed qty, 18 dp; None when nothing executed.
fn avg_price(executed: Decimal, cum_quote: Decimal) -> Option<Price> {
    (executed > Decimal::ZERO).then(|| {
        (cum_quote / executed)
            .round_dp_with_strategy(18, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
    })
}

/// REST order object (GET/POST/DELETE /api/v3/order, /api/v3/openOrders).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestOrder {
    symbol: String,
    order_id: u64,
    client_order_id: String,
    #[serde(default)]
    orig_client_order_id: Option<String>,
    price: String,
    orig_qty: String,
    executed_qty: String,
    cummulative_quote_qty: String,
    status: String,
    #[serde(default)]
    time_in_force: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    side: String,
    #[serde(default)]
    time: Option<i64>,
    #[serde(default)]
    update_time: Option<i64>,
    #[serde(default)]
    transact_time: Option<i64>,
    #[serde(default)]
    working_time: Option<i64>,
    #[serde(default)]
    fills: Vec<RestOrderFill>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestOrderFill {
    price: String,
    qty: String,
    commission: String,
    commission_asset: String,
    trade_id: u64,
}

/// A parsed REST order plus Binance's numeric order id.
#[derive(Debug, Clone, PartialEq)]
pub struct ExchangeOrder {
    /// Binance orderId.
    pub order_id: u64,
    /// The order (mode live, strategy_id None).
    pub order: Order,
    /// Fills included in a FULL POST response (immediate matches are taker).
    pub fills: Vec<Fill>,
}

impl RestOrder {
    fn into_domain(self) -> Result<ExchangeOrder, ExchangeError> {
        let symbol = symbol(&self.symbol)?;
        // On DELETE responses clientOrderId is the cancel request's id; ours is the original.
        let coid = match self.orig_client_order_id.as_deref() {
            Some(c) if !c.is_empty() => c,
            _ => self.client_order_id.as_str(),
        };
        let client_order_id = client_order_id(coid)?;
        let executed = dec("executedQty", &self.executed_qty)?;
        let cum_quote = dec("cummulativeQuoteQty", &self.cummulative_quote_qty)?;
        let order_type = order_type(&self.kind)?;
        let side = side(&self.side)?;
        let price = match order_type {
            OrderType::Market => None,
            _ => Some(dec("price", &self.price)?.normalize()),
        };
        let created_ms = self
            .time
            .or(self.transact_time)
            .or(self.working_time)
            .unwrap_or(0);
        let updated_ms = self
            .update_time
            .or(self.transact_time)
            .unwrap_or(created_ms);
        let order = Order {
            client_order_id: client_order_id.clone(),
            exchange_order_id: Some(self.order_id.to_string()),
            strategy_id: None,
            symbol: symbol.clone(),
            side,
            order_type,
            time_in_force: time_in_force(self.time_in_force.as_deref())?,
            price,
            qty: dec("origQty", &self.orig_qty)?.normalize(),
            filled_qty: executed.normalize(),
            avg_fill_price: avg_price(executed, cum_quote),
            status: order_status(&self.status, executed)?,
            mode: Mode::Live,
            reject_reason: None,
            created_ms,
            updated_ms,
        };
        let fills = self
            .fills
            .iter()
            .map(|f| {
                Ok(Fill {
                    fill_id: f.trade_id.to_string(),
                    client_order_id: client_order_id.clone(),
                    strategy_id: None,
                    symbol: symbol.clone(),
                    side,
                    price: dec("fills.price", &f.price)?.normalize(),
                    qty: dec("fills.qty", &f.qty)?.normalize(),
                    fee: dec("fills.commission", &f.commission)?.normalize(),
                    fee_asset: f.commission_asset.clone(),
                    liquidity: Liquidity::Taker,
                    mode: Mode::Live,
                    ts_ms: updated_ms,
                })
            })
            .collect::<Result<Vec<_>, ExchangeError>>()?;
        Ok(ExchangeOrder {
            order_id: self.order_id,
            order,
            fills,
        })
    }
}

/// One REST order object (GET/POST FULL/DELETE /api/v3/order).
pub fn parse_order(body: &str) -> Result<ExchangeOrder, ExchangeError> {
    serde_json::from_str::<RestOrder>(body)
        .map_err(decode("order"))?
        .into_domain()
}

/// GET /api/v3/openOrders.
pub fn parse_open_orders(body: &str) -> Result<Vec<ExchangeOrder>, ExchangeError> {
    serde_json::from_str::<Vec<RestOrder>>(body)
        .map_err(decode("open orders"))?
        .into_iter()
        .map(RestOrder::into_domain)
        .collect()
}

/// One row of GET /api/v3/myTrades. myTrades has no clientOrderId, only orderId.
#[derive(Debug, Clone, PartialEq)]
pub struct MyTrade {
    /// Binance orderId of the order this trade belongs to.
    pub order_id: u64,
    /// Binance trade id.
    pub trade_id: u64,
    /// Symbol.
    pub symbol: Symbol,
    /// Own side.
    pub side: Side,
    /// Price.
    pub price: Price,
    /// Base quantity.
    pub qty: Qty,
    /// Commission.
    pub fee: Decimal,
    /// Commission asset.
    pub fee_asset: String,
    /// Maker or taker.
    pub liquidity: Liquidity,
    /// Trade time.
    pub ts_ms: TsMs,
}

impl MyTrade {
    /// The domain fill, given the order's client order id.
    pub fn to_fill(&self, client_order_id: ClientOrderId) -> Fill {
        Fill {
            fill_id: self.trade_id.to_string(),
            client_order_id,
            strategy_id: None,
            symbol: self.symbol.clone(),
            side: self.side,
            price: self.price,
            qty: self.qty,
            fee: self.fee,
            fee_asset: self.fee_asset.clone(),
            liquidity: self.liquidity,
            mode: Mode::Live,
            ts_ms: self.ts_ms,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestTrade {
    symbol: String,
    id: u64,
    order_id: u64,
    price: String,
    qty: String,
    commission: String,
    commission_asset: String,
    time: i64,
    is_buyer: bool,
    is_maker: bool,
}

/// GET /api/v3/myTrades.
pub fn parse_my_trades(body: &str) -> Result<Vec<MyTrade>, ExchangeError> {
    serde_json::from_str::<Vec<RestTrade>>(body)
        .map_err(decode("my trades"))?
        .into_iter()
        .map(|t| {
            Ok(MyTrade {
                order_id: t.order_id,
                trade_id: t.id,
                symbol: symbol(&t.symbol)?,
                side: if t.is_buyer { Side::Buy } else { Side::Sell },
                price: dec("price", &t.price)?.normalize(),
                qty: dec("qty", &t.qty)?.normalize(),
                fee: dec("commission", &t.commission)?.normalize(),
                fee_asset: t.commission_asset,
                liquidity: if t.is_maker {
                    Liquidity::Maker
                } else {
                    Liquidity::Taker
                },
                ts_ms: t.time,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct RestAccount {
    balances: Vec<RestBalance>,
}

#[derive(Deserialize)]
struct RestBalance {
    asset: String,
    free: String,
    locked: String,
}

/// GET /api/v3/account → balances.
pub fn parse_account(body: &str) -> Result<Vec<Balance>, ExchangeError> {
    serde_json::from_str::<RestAccount>(body)
        .map_err(decode("account"))?
        .balances
        .into_iter()
        .map(|b| {
            Ok(Balance {
                free: dec("free", &b.free)?.normalize(),
                locked: dec("locked", &b.locked)?.normalize(),
                asset: b.asset,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct ExecReport {
    s: String,
    c: String,
    #[serde(rename = "C", default)]
    orig_c: Option<String>,
    #[serde(rename = "S")]
    side: String,
    o: String,
    #[serde(default)]
    f: Option<String>,
    q: String,
    p: String,
    x: String,
    #[serde(rename = "X")]
    status: String,
    #[serde(default)]
    r: Option<String>,
    i: u64,
    l: String,
    z: String,
    #[serde(rename = "L")]
    last_price: String,
    n: Option<String>,
    #[serde(rename = "N")]
    fee_asset: Option<String>,
    #[serde(rename = "T")]
    tx_time: i64,
    t: i64,
    m: bool,
    #[serde(rename = "O")]
    created: i64,
    #[serde(rename = "Z")]
    cum_quote: String,
}

/// Parses one user-data-stream message. Accepts the WS API envelope
/// `{"subscriptionId":0,"event":{…}}` and the bare event. Returns `Ok(None)` for anything that
/// is not an `executionReport` (account updates, WS API responses, …). The fill is present only
/// for `x == "TRADE"`.
pub fn parse_execution_report(text: &str) -> Result<Option<(Order, Option<Fill>)>, ExchangeError> {
    let v: Value = serde_json::from_str(text).map_err(decode("user data"))?;
    let ev = v.get("event").unwrap_or(&v);
    if ev.get("e").and_then(Value::as_str) != Some("executionReport") {
        return Ok(None);
    }
    let r: ExecReport = serde_json::from_value(ev.clone()).map_err(decode("executionReport"))?;
    let symbol = symbol(&r.s)?;
    // On cancels `c` is the cancel request's id and `C` the original client order id.
    let coid = match r.orig_c.as_deref() {
        Some(c) if !c.is_empty() => c,
        _ => r.c.as_str(),
    };
    let client_order_id = client_order_id(coid)?;
    let executed = dec("z", &r.z)?;
    let order_type = order_type(&r.o)?;
    let side = side(&r.side)?;
    let status = order_status(&r.status, executed)?;
    let reject_reason = match (status, r.r.as_deref()) {
        (OrderStatus::Rejected, Some(reason)) if reason != "NONE" => Some(reason.to_string()),
        _ => None,
    };
    let order = Order {
        client_order_id: client_order_id.clone(),
        exchange_order_id: Some(r.i.to_string()),
        strategy_id: None,
        symbol: symbol.clone(),
        side,
        order_type,
        time_in_force: time_in_force(r.f.as_deref())?,
        price: match order_type {
            OrderType::Market => None,
            _ => Some(dec("p", &r.p)?.normalize()),
        },
        qty: dec("q", &r.q)?.normalize(),
        filled_qty: executed.normalize(),
        avg_fill_price: avg_price(executed, dec("Z", &r.cum_quote)?),
        status,
        mode: Mode::Live,
        reject_reason,
        created_ms: r.created,
        updated_ms: r.tx_time,
    };
    let fill = if r.x == "TRADE" {
        if r.t < 0 {
            return Err(ExchangeError::Decode(
                "TRADE report without trade id".into(),
            ));
        }
        Some(Fill {
            fill_id: r.t.to_string(),
            client_order_id,
            strategy_id: None,
            symbol: symbol.clone(),
            side,
            price: dec("L", &r.last_price)?.normalize(),
            qty: dec("l", &r.l)?.normalize(),
            fee: match r.n.as_deref() {
                Some(n) => dec("n", n)?.normalize(),
                None => Decimal::ZERO,
            },
            fee_asset: r.fee_asset.unwrap_or_else(|| symbol.quote().to_string()),
            liquidity: if r.m {
                Liquidity::Maker
            } else {
                Liquidity::Taker
            },
            mode: Mode::Live,
            ts_ms: r.tx_time,
        })
    } else {
        None
    };
    Ok(Some((order, fill)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    const TRADE: &str = include_str!("../../tests/fixtures/trade.json");
    const DEPTH: &str = include_str!("../../tests/fixtures/depth_update.json");
    const KLINE: &str = include_str!("../../tests/fixtures/kline.json");
    const SNAP: &str = include_str!("../../tests/fixtures/depth_snapshot.json");
    const INFO: &str = include_str!("../../tests/fixtures/exchange_info.json");

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    fn combined(stream: &str, data: &str) -> String {
        format!(r#"{{"stream":"{stream}","data":{}}}"#, data.trim())
    }

    #[test]
    fn trade_raw_and_combined() {
        let want = MarketEvent::Trade(Trade {
            symbol: btc(),
            trade_id: 3245123,
            price: dec!(37000.10),
            qty: dec!(0.00150),
            ts_ms: 1700000000120,
            buyer_is_maker: true,
        });
        assert_eq!(parse_stream_message(TRADE).unwrap(), Some(want.clone()));
        let c = combined("btcusdt@trade", TRADE);
        assert_eq!(parse_stream_message(&c).unwrap(), Some(want));
    }

    #[test]
    fn depth_update() {
        let c = combined("btcusdt@depth@100ms", DEPTH);
        let Some(MarketEvent::Depth(d)) = parse_stream_message(&c).unwrap() else {
            panic!("not depth")
        };
        assert_eq!(d.first_update_id, 1001);
        assert_eq!(d.final_update_id, 1005);
        assert_eq!(d.ts_ms, 1700000000200);
        assert_eq!(d.bids.len(), 2);
        assert_eq!(d.bids[1].qty, dec!(0));
        assert_eq!(d.asks[0].price, dec!(37000.20));
    }

    #[test]
    fn kline_closed_and_unclosed() {
        let Some(MarketEvent::Candle(c)) = parse_stream_message(KLINE).unwrap() else {
            panic!("not candle")
        };
        assert_eq!(c.interval, Interval::M1);
        assert_eq!(c.open_time_ms, 1700000000000);
        assert_eq!(c.close_time_ms, 1700000059999);
        assert_eq!(c.open, dec!(37000.00));
        assert_eq!(c.high, dec!(37020.00));
        assert_eq!(c.low, dec!(36990.00));
        assert_eq!(c.close, dec!(37010.00));
        assert_eq!(c.volume, dec!(12.5));
        assert_eq!(c.quote_volume, dec!(462600.0));
        assert_eq!(c.trades, 101);
        assert!(c.closed);

        let unclosed = KLINE.replace(r#""x":true"#, r#""x":false"#);
        let Some(MarketEvent::Candle(c)) = parse_stream_message(&unclosed).unwrap() else {
            panic!("not candle")
        };
        assert!(!c.closed);
    }

    #[test]
    fn ignorable_and_malformed() {
        assert_eq!(
            parse_stream_message(r#"{"result":null,"id":1}"#).unwrap(),
            None
        );
        assert_eq!(
            parse_stream_message(r#"{"e":"24hrTicker","s":"BTCUSDT"}"#).unwrap(),
            None
        );
        for bad in [
            "not json",
            r#"{"foo":1}"#,
            r#"{"e":"trade","s":"BTCUSDT"}"#,
            &TRADE.replace("37000.10", "abc"),
            &KLINE.replace(r#""i":"1m""#, r#""i":"2m""#),
            &DEPTH.replace("\"BTCUSDT\"", "\"btc\""),
        ] {
            assert!(
                matches!(parse_stream_message(bad), Err(ExchangeError::Decode(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn depth_snapshot() {
        let s = parse_depth_snapshot(&btc(), SNAP).unwrap();
        assert_eq!(s.last_update_id, 1000);
        assert_eq!(
            s.bids,
            vec![BookLevel {
                price: dec!(36999.90),
                qty: dec!(1.000)
            }]
        );
        assert_eq!(s.asks[0].qty, dec!(0.400));
        assert!(matches!(
            parse_depth_snapshot(&btc(), r#"{"lastUpdateId":1}"#),
            Err(ExchangeError::Decode(_))
        ));
        assert!(matches!(
            parse_depth_snapshot(&btc(), r#"{"lastUpdateId":1,"bids":[["x","1"]],"asks":[]}"#),
            Err(ExchangeError::Decode(_))
        ));
    }

    #[test]
    fn klines_drop_forming() {
        let body = r#"[
          [1700000000000,"37000.00","37020.00","36990.00","37010.00","12.5",1700000059999,"462600.0",101,"6.1","225700.0","0"],
          [1700000060000,"37010.00","37011.00","37000.00","37005.00","1.5",1700000119999,"55500.0",7,"0.1","3700.0","0"]
        ]"#;
        let all = parse_klines(&btc(), Interval::M1, body, 1700000120000).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|c| c.closed));
        assert_eq!(all[1].close, dec!(37005.00));
        assert_eq!(all[0].trades, 101);
        let closed = parse_klines(&btc(), Interval::M1, body, 1700000119999).unwrap();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].open_time_ms, 1700000000000);
        assert!(matches!(
            parse_klines(&btc(), Interval::M1, r#"[[1,"a"]]"#, 0),
            Err(ExchangeError::Decode(_))
        ));
        assert!(matches!(
            parse_klines(&btc(), Interval::M1, "{}", 0),
            Err(ExchangeError::Decode(_))
        ));
    }

    #[test]
    fn symbol_rules() {
        let r = parse_symbol_rules(&btc(), INFO).unwrap();
        assert_eq!(r.tick_size, dec!(0.01));
        assert_eq!(r.step_size, dec!(0.00001));
        assert_eq!(r.min_qty, dec!(0.00001));
        assert_eq!(r.min_notional, dec!(5));

        let legacy = INFO.replace(
            r#""filterType":"NOTIONAL""#,
            r#""filterType":"MIN_NOTIONAL""#,
        );
        assert_eq!(
            parse_symbol_rules(&btc(), &legacy).unwrap().min_notional,
            dec!(5)
        );
        let eth = Symbol::parse("ETHUSDT").unwrap();
        assert!(matches!(
            parse_symbol_rules(&eth, INFO),
            Err(ExchangeError::NotFound(_))
        ));
        let no_tick = INFO.replace("tickSize", "tickSizeX");
        assert!(matches!(
            parse_symbol_rules(&btc(), &no_tick),
            Err(ExchangeError::Decode(_))
        ));
        let zero_tick = INFO.replace(r#""tickSize":"0.01000000""#, r#""tickSize":"0""#);
        assert!(matches!(
            parse_symbol_rules(&btc(), &zero_tick),
            Err(ExchangeError::Decode(_))
        ));
        assert!(matches!(
            parse_symbol_rules(&btc(), "[]"),
            Err(ExchangeError::Decode(_))
        ));
    }

    /// Checklist #1/#10: every relevant filter and the symbol status are parsed (zero =
    /// disabled = None).
    #[test]
    fn symbol_filters_parse_all_relevant_filters() {
        let f = parse_symbol_filters(&btc(), INFO).unwrap();
        assert_eq!(f.status, "TRADING");
        assert_eq!(f.max_qty, Some(dec!(9000)));
        assert_eq!(f.min_price, Some(dec!(0.01)));
        assert_eq!(f.max_price, Some(dec!(1000000)));
        assert_eq!(f.market_min_qty, None);
        assert_eq!(f.market_max_qty, Some(dec!(105)));
        assert_eq!(f.market_step_size, None);
        assert_eq!(f.min_notional, Some(dec!(5)));
        assert!(f.apply_min_to_market);
        assert_eq!(f.max_notional, Some(dec!(9000000)));
        assert!(!f.apply_max_to_market);
        assert_eq!(f.max_num_orders, None);
        let more = INFO
            .replace(r#""status":"TRADING""#, r#""status":"BREAK""#)
            .replace(
                r#"{"filterType":"ICEBERG_PARTS","limit":10}"#,
                r#"{"filterType":"PERCENT_PRICE_BY_SIDE","bidMultiplierUp":"5","bidMultiplierDown":"0.2","askMultiplierUp":"5","askMultiplierDown":"0.2","avgPriceMins":5},{"filterType":"MAX_NUM_ORDERS","maxNumOrders":200}"#,
            );
        let f = parse_symbol_filters(&btc(), &more).unwrap();
        assert_eq!(f.status, "BREAK");
        assert!(!f.is_trading());
        assert_eq!(f.bid_multiplier_up, Some(dec!(5)));
        assert_eq!(f.ask_multiplier_down, Some(dec!(0.2)));
        assert_eq!(f.max_num_orders, Some(200));
        let legacy = INFO.replace(
            r#"{"filterType":"NOTIONAL","minNotional":"5.00000000","applyMinToMarket":true,"maxNotional":"9000000.00000000","applyMaxToMarket":false,"avgPriceMins":5}"#,
            r#"{"filterType":"MIN_NOTIONAL","minNotional":"10.0","applyToMarket":true,"avgPriceMins":5}"#,
        );
        let f = parse_symbol_filters(&btc(), &legacy).unwrap();
        assert_eq!(
            (f.min_notional, f.apply_min_to_market, f.max_notional),
            (Some(dec!(10)), true, None)
        );
        assert!(matches!(
            parse_symbol_filters(&Symbol::parse("ETHUSDT").unwrap(), INFO),
            Err(ExchangeError::NotFound(_))
        ));
        assert!(parse_symbol_filters(&btc(), &INFO.replace("9000.00000000", "x")).is_err());
    }

    /// Was `server_shutdown_is_not_an_event` (checklist #5/#10): the event was ignored.
    #[test]
    fn server_shutdown_is_detected_in_every_wrapper() {
        for t in [
            r#"{"e":"serverShutdown","E":1700000000000}"#,
            r#"{"stream":"btcusdt@trade","data":{"e":"serverShutdown","E":1}}"#,
            r#"{"subscriptionId":0,"event":{"e":"serverShutdown","E":1}}"#,
        ] {
            assert!(is_server_shutdown(t), "{t}");
        }
        for t in [r#"{"e":"trade"}"#, "not json", r#"{"result":null,"id":1}"#] {
            assert!(!is_server_shutdown(t), "{t}");
        }
    }

    #[test]
    fn http_errors() {
        assert_eq!(
            map_http_error(429, Some(3), ""),
            ExchangeError::RateLimited {
                retry_after_ms: Some(3000)
            }
        );
        assert_eq!(
            map_http_error(418, None, ""),
            ExchangeError::RateLimited {
                retry_after_ms: None
            }
        );
        assert!(matches!(
            map_http_error(503, None, "x"),
            ExchangeError::Network(_)
        ));
        assert_eq!(
            map_http_error(400, None, r#"{"code":-1121,"msg":"Invalid symbol."}"#),
            ExchangeError::Rejected {
                code: -1121,
                message: "Invalid symbol.".into()
            }
        );
        assert_eq!(
            map_http_error(404, None, "nope"),
            ExchangeError::Rejected {
                code: 404,
                message: "nope".into()
            }
        );
        assert!(matches!(
            map_http_error(302, None, ""),
            ExchangeError::Network(_)
        ));
    }

    /// -1006/-1007 mean "execution status unknown" with any HTTP status: never a rejection
    /// (a Rejected submit is treated as definitely not placed).
    #[test]
    fn minus_1006_1007_with_4xx_are_unknown_outcome() {
        for (status, code) in [(400, -1006), (408, -1007), (400, -1007), (429, -1007)] {
            let body = format!(
                r#"{{"code":{code},"msg":"Timeout waiting for response from backend server. Send status unknown; execution status unknown."}}"#
            );
            let e = map_http_error(status, None, &body);
            if status == 429 {
                assert!(matches!(e, ExchangeError::RateLimited { .. }), "{e:?}");
            } else {
                assert!(
                    matches!(e, ExchangeError::Network(_)),
                    "{status} {code}: {e:?}"
                );
            }
        }
    }

    const ORDER_FULL: &str = include_str!("../../tests/fixtures/order_full.json");
    const OPEN_ORDERS: &str = include_str!("../../tests/fixtures/open_orders.json");
    const MY_TRADES: &str = include_str!("../../tests/fixtures/my_trades.json");
    const ACCOUNT: &str = include_str!("../../tests/fixtures/account.json");
    const ER_NEW: &str = include_str!("../../tests/fixtures/exec_report_new.json");
    const ER_TRADE: &str = include_str!("../../tests/fixtures/exec_report_trade.json");
    const ER_CANCELED: &str = include_str!("../../tests/fixtures/exec_report_canceled.json");

    #[test]
    fn order_full_with_fills() {
        let o = parse_order(ORDER_FULL).unwrap();
        assert_eq!(o.order_id, 28);
        let ord = &o.order;
        assert_eq!(
            ord.client_order_id.as_str(),
            "mb0190a1b2c3d47e5f8a9b000000000001"
        );
        assert_eq!(ord.exchange_order_id.as_deref(), Some("28"));
        assert_eq!(ord.status, OrderStatus::PartiallyFilled);
        assert_eq!(ord.order_type, OrderType::Limit);
        assert_eq!(ord.side, Side::Buy);
        assert_eq!(ord.price, Some(dec!(42000)));
        assert_eq!(ord.qty, dec!(0.002));
        assert_eq!(ord.filled_qty, dec!(0.001));
        assert_eq!(ord.avg_fill_price, Some(dec!(42000)));
        assert_eq!(ord.mode, Mode::Live);
        assert_eq!(
            (ord.created_ms, ord.updated_ms),
            (1704067200123, 1704067200123)
        );
        assert_eq!(o.fills.len(), 1);
        let f = &o.fills[0];
        assert_eq!(f.fill_id, "501");
        assert_eq!(
            (f.price, f.qty, f.fee),
            (dec!(42000), dec!(0.001), dec!(0.000001))
        );
        assert_eq!(f.fee_asset, "BTC");
        assert_eq!(f.liquidity, Liquidity::Taker);
    }

    #[test]
    fn open_orders_and_pending_cancel() {
        let v = parse_open_orders(OPEN_ORDERS).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].order.order_type, OrderType::LimitMaker);
        assert_eq!(v[0].order.status, OrderStatus::New);
        assert_eq!(v[0].order.avg_fill_price, None);
        assert_eq!(
            (v[0].order.created_ms, v[0].order.updated_ms),
            (1704067200000, 1704067200500)
        );
        // PENDING_CANCEL keeps the open status implied by the executed qty.
        assert_eq!(v[1].order.status, OrderStatus::PartiallyFilled);
        assert_eq!(v[1].order.avg_fill_price, Some(dec!(45000)));
        assert!(parse_open_orders("{}").is_err());
    }

    #[test]
    fn status_map() {
        for (s, want) in [
            ("NEW", OrderStatus::New),
            ("PARTIALLY_FILLED", OrderStatus::PartiallyFilled),
            ("FILLED", OrderStatus::Filled),
            ("CANCELED", OrderStatus::Canceled),
            ("REJECTED", OrderStatus::Rejected),
            ("EXPIRED", OrderStatus::Expired),
            ("EXPIRED_IN_MATCH", OrderStatus::Expired),
            ("PENDING_CANCEL", OrderStatus::New),
        ] {
            assert_eq!(order_status(s, Decimal::ZERO).unwrap(), want, "{s}");
        }
        assert!(order_status("WEIRD", Decimal::ZERO).is_err());
    }

    #[test]
    fn cancel_response_uses_orig_client_order_id() {
        let body = r#"{"symbol":"BTCUSDT","origClientOrderId":"mbabc","orderId":5,"orderListId":-1,
            "clientOrderId":"cancelReq1","transactTime":10,"price":"1.0","origQty":"2.0",
            "executedQty":"0","cummulativeQuoteQty":"0","status":"CANCELED","timeInForce":"GTC",
            "type":"LIMIT","side":"SELL"}"#;
        let o = parse_order(body).unwrap().order;
        assert_eq!(o.client_order_id.as_str(), "mbabc");
        assert_eq!(o.status, OrderStatus::Canceled);
        assert_eq!(o.side, Side::Sell);
        let market = body.replace("\"LIMIT\"", "\"MARKET\"");
        assert_eq!(parse_order(&market).unwrap().order.price, None);
        assert!(parse_order(&body.replace("\"2.0\"", "\"x\"")).is_err());
    }

    #[test]
    fn my_trades() {
        let v = parse_my_trades(MY_TRADES).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].order_id, v[0].trade_id), (28, 501));
        assert_eq!(v[0].side, Side::Buy);
        assert_eq!(v[0].liquidity, Liquidity::Taker);
        assert_eq!(v[1].side, Side::Sell);
        assert_eq!(v[1].liquidity, Liquidity::Maker);
        assert_eq!(v[1].fee, dec!(0.0225));
        let f = v[1].to_fill(ClientOrderId::parse("mbx").unwrap());
        assert_eq!(f.fill_id, "502");
        assert_eq!(f.client_order_id.as_str(), "mbx");
        assert_eq!(f.mode, Mode::Live);
        assert_eq!(f.ts_ms, 1704067201500);
    }

    #[test]
    fn account_balances() {
        let b = parse_account(ACCOUNT).unwrap();
        assert_eq!(b.len(), 2);
        assert_eq!(b[1].asset, "USDT");
        assert_eq!((b[1].free, b[1].locked), (dec!(10000), dec!(40)));
        assert!(parse_account("[]").is_err());
    }

    #[test]
    fn execution_report_new() {
        let (o, f) = parse_execution_report(ER_NEW).unwrap().unwrap();
        assert!(f.is_none());
        assert_eq!(o.status, OrderStatus::New);
        assert_eq!(
            o.client_order_id.as_str(),
            "mb0190a1b2c3d47e5f8a9b000000000002"
        );
        assert_eq!(o.order_type, OrderType::LimitMaker);
        assert_eq!(o.price, Some(dec!(40000)));
        assert_eq!(o.exchange_order_id.as_deref(), Some("30"));
    }

    #[test]
    fn execution_report_trade() {
        let (o, f) = parse_execution_report(ER_TRADE).unwrap().unwrap();
        assert_eq!(o.status, OrderStatus::Filled);
        assert_eq!(o.filled_qty, dec!(0.001));
        assert_eq!(o.avg_fill_price, Some(dec!(40000)));
        let f = f.unwrap();
        assert_eq!(f.fill_id, "777");
        assert_eq!(
            (f.price, f.qty, f.fee),
            (dec!(40000), dec!(0.001), dec!(0.04))
        );
        assert_eq!(f.fee_asset, "USDT");
        assert_eq!(f.liquidity, Liquidity::Maker);
        assert_eq!(f.ts_ms, 1704067260099);
    }

    #[test]
    fn execution_report_canceled_bare_event() {
        let (o, f) = parse_execution_report(ER_CANCELED).unwrap().unwrap();
        assert!(f.is_none());
        assert_eq!(
            o.client_order_id.as_str(),
            "mb0190a1b2c3d47e5f8a9b000000000003"
        );
        assert_eq!(o.status, OrderStatus::Canceled);
        assert_eq!(o.filled_qty, dec!(0.0005));
    }

    #[test]
    fn execution_report_ignores_other_messages() {
        let acct =
            r#"{"subscriptionId":0,"event":{"e":"outboundAccountPosition","E":1,"u":1,"B":[]}}"#;
        assert_eq!(parse_execution_report(acct).unwrap(), None);
        let resp = r#"{"id":"x","status":200,"result":{"subscriptionId":0}}"#;
        assert_eq!(parse_execution_report(resp).unwrap(), None);
        assert!(parse_execution_report("not json").is_err());
        let bad = ER_NEW.replace("\"X\":\"NEW\"", "\"X\":\"???\"");
        assert!(parse_execution_report(&bad).is_err());
    }
}
