//! Pure parsers for Binance public market-data payloads. No I/O, no clock.

use std::str::FromStr;

use makerbook_domain::{
    BookLevel, BookSnapshot, Candle, Decimal, DepthUpdate, ExchangeError, Interval, MarketEvent,
    Symbol, SymbolRules, Trade, TsMs,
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
    filters: Vec<Value>,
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

/// Maps a non-success HTTP response: 429/418 → RateLimited, 5xx → Network, other 4xx →
/// Rejected (Binance `code`/`msg` when the body has them), anything else → Network.
pub fn map_http_error(status: u16, retry_after_s: Option<u64>, body: &str) -> ExchangeError {
    match status {
        429 | 418 => ExchangeError::RateLimited {
            retry_after_ms: retry_after_s.map(|s| s.saturating_mul(1000)),
        },
        500..=599 => ExchangeError::Network(format!("http {status}")),
        400..=499 => match serde_json::from_str::<ApiError>(body) {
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
}
