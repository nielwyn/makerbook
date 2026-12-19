//! WebSocket connection loop and URL builders for Binance public market data.

use std::time::Duration;

use futures_util::StreamExt;
use makerbook_domain::{ExchangeError, Interval, MarketEvent, MarketStream, StreamKind, Symbol};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_stream::wrappers::ReceiverStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::parse::parse_stream_message;
use crate::Backoff;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const BACKOFF_INITIAL_MS: u64 = 250;
const BACKOFF_MAX_MS: u64 = 30_000;
/// A connection that stayed up this long resets the backoff.
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// Binance pings every ~20 s; silence this long means the connection is dead.
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const CHANNEL_CAPACITY: usize = 65_536;

fn base(url: &str) -> &str {
    url.trim_end_matches('/')
}

fn stream_name(symbol: &str, kind: StreamKind) -> String {
    match kind {
        StreamKind::Trades => format!("{symbol}@trade"),
        StreamKind::Depth => format!("{symbol}@depth@100ms"),
        StreamKind::Candles(i) => format!("{symbol}@kline_{}", i.as_str()),
    }
}

/// `{ws_url}/stream?streams=btcusdt@trade/btcusdt@depth@100ms/btcusdt@kline_1m`.
pub(crate) fn stream_url(
    ws_url: &str,
    symbol: &Symbol,
    streams: &[StreamKind],
) -> Result<String, ExchangeError> {
    if streams.is_empty() {
        return Err(ExchangeError::Unsupported("subscribe with no streams"));
    }
    let sym = symbol.to_string().to_lowercase();
    let names: Vec<String> = streams.iter().map(|k| stream_name(&sym, *k)).collect();
    Ok(format!(
        "{}/stream?streams={}",
        base(ws_url),
        names.join("/")
    ))
}

pub(crate) fn depth_url(rest_url: &str, symbol: &Symbol, limit: u16) -> String {
    format!(
        "{}/api/v3/depth?symbol={symbol}&limit={limit}",
        base(rest_url)
    )
}

/// `end_inclusive_ms` is passed as Binance `endTime` (inclusive on open time).
pub(crate) fn klines_url(
    rest_url: &str,
    symbol: &Symbol,
    interval: Interval,
    start_ms: i64,
    end_inclusive_ms: i64,
    limit: u16,
) -> String {
    format!(
        "{}/api/v3/klines?symbol={symbol}&interval={}&startTime={start_ms}&endTime={end_inclusive_ms}&limit={limit}",
        base(rest_url),
        interval.as_str()
    )
}

pub(crate) fn exchange_info_url(rest_url: &str, symbol: &Symbol) -> String {
    format!("{}/api/v3/exchangeInfo?symbol={symbol}", base(rest_url))
}

async fn connect(url: &str, timeout: Duration) -> Result<Ws, ExchangeError> {
    match tokio::time::timeout(timeout, tokio_tungstenite::connect_async(url)).await {
        Err(_) => Err(ExchangeError::Timeout),
        Ok(Err(e)) => Err(ExchangeError::Network(e.to_string())),
        Ok(Ok((ws, _resp))) => Ok(ws),
    }
}

/// Connects once (errors are returned), then keeps the stream alive in a background task,
/// reconnecting with backoff and yielding exactly one `Err(Disconnected)` per outage.
pub(crate) async fn subscribe(
    url: String,
    timeout: Duration,
) -> Result<MarketStream, ExchangeError> {
    let ws = connect(&url, timeout).await?;
    tracing::info!(url = %url, "market ws connected");
    let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
    tokio::spawn(run(ws, url, timeout, tx));
    Ok(Box::pin(ReceiverStream::new(rx)))
}

type Tx = mpsc::Sender<Result<MarketEvent, ExchangeError>>;

enum End {
    /// The consumer dropped the stream.
    Gone,
    /// The connection ended.
    Disconnected,
}

async fn read_until_closed(ws: &mut Ws, tx: &Tx) -> End {
    loop {
        let next = tokio::select! {
            _ = tx.closed() => return End::Gone,
            n = tokio::time::timeout(IDLE_TIMEOUT, ws.next()) => n,
        };
        let msg = match next {
            Err(_) => {
                tracing::warn!("market ws idle timeout");
                return End::Disconnected;
            }
            Ok(None) => return End::Disconnected,
            Ok(Some(Err(e))) => {
                tracing::warn!(error = %e, "market ws read error");
                return End::Disconnected;
            }
            Ok(Some(Ok(m))) => m,
        };
        // Pings are answered by tungstenite while we keep reading.
        let item = match msg {
            Message::Text(t) => match parse_stream_message(t.as_str()) {
                Ok(Some(ev)) => Ok(ev),
                Ok(None) => continue,
                Err(e) => Err(e),
            },
            Message::Close(frame) => {
                tracing::info!(?frame, "market ws closed by server");
                return End::Disconnected;
            }
            _ => continue,
        };
        if tx.send(item).await.is_err() {
            return End::Gone;
        }
    }
}

async fn run(first: Ws, url: String, timeout: Duration, tx: Tx) {
    let mut backoff = Backoff::new(BACKOFF_INITIAL_MS, BACKOFF_MAX_MS);
    let mut ws = first;
    loop {
        let connected_at = Instant::now();
        if let End::Gone = read_until_closed(&mut ws, &tx).await {
            return;
        }
        if connected_at.elapsed() >= STABLE_AFTER {
            backoff.reset();
        }
        if tx.send(Err(ExchangeError::Disconnected)).await.is_err() {
            return;
        }
        ws = loop {
            let delay = backoff.next_delay_ms();
            tracing::info!(delay_ms = delay, "market ws reconnecting");
            tokio::select! {
                _ = tx.closed() => return,
                _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
            }
            match connect(&url, timeout).await {
                Ok(ws) => {
                    tracing::info!(url = %url, "market ws reconnected");
                    break ws;
                }
                Err(e) => tracing::warn!(error = %e, "market ws reconnect failed"),
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    #[test]
    fn builds_stream_url() {
        let u = stream_url(
            "wss://stream.binance.com:9443/",
            &btc(),
            &[
                StreamKind::Trades,
                StreamKind::Depth,
                StreamKind::Candles(Interval::M1),
            ],
        )
        .unwrap();
        assert_eq!(
            u,
            "wss://stream.binance.com:9443/stream?streams=btcusdt@trade/btcusdt@depth@100ms/btcusdt@kline_1m"
        );
        assert!(matches!(
            stream_url("wss://x", &btc(), &[]),
            Err(ExchangeError::Unsupported(_))
        ));
    }

    #[test]
    fn builds_rest_urls() {
        let r = "https://api.binance.com";
        assert_eq!(
            depth_url(r, &btc(), 1000),
            "https://api.binance.com/api/v3/depth?symbol=BTCUSDT&limit=1000"
        );
        assert_eq!(
            klines_url(&format!("{r}/"), &btc(), Interval::H1, 10, 99, 500),
            "https://api.binance.com/api/v3/klines?symbol=BTCUSDT&interval=1h&startTime=10&endTime=99&limit=500"
        );
        assert_eq!(
            exchange_info_url(r, &btc()),
            "https://api.binance.com/api/v3/exchangeInfo?symbol=BTCUSDT"
        );
    }
}
