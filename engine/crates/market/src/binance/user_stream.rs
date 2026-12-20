//! Spot testnet user-data stream over the WebSocket API.
//!
//! Mechanism (verified against the Binance spot API docs/changelog, Dec 2026): listenKeys
//! (`POST /api/v3/userDataStream`, `userDataStream.start`) were retired on 2026-02-20. The
//! stream is opened on `wss://ws-api.testnet.binance.vision/ws-api/v3` with the signed request
//! `userDataStream.subscribe.signature` (works with HMAC keys, no `session.logon`). Events then
//! arrive as `{"subscriptionId":N,"event":{…}}` text frames on the same connection.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use makerbook_domain::{ExchangeError, Fill, Order};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_stream::wrappers::ReceiverStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::parse::parse_execution_report;
use super::sign::sign_query;
use super::trade::{local_now_ms, BinanceTestnet, TestnetCredentials, TimeSync, RECV_WINDOW_MS};
use crate::Backoff;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const BACKOFF_INITIAL_MS: u64 = 500;
const BACKOFF_MAX_MS: u64 = 30_000;
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// The WS API pings every ~20 s.
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const CHANNEL_CAPACITY: usize = 4_096;
const SUBSCRIBE_ID: &str = "makerbook-user-stream";

/// One item of the user-data stream.
// Low-frequency stream; boxing the payload buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum UserStreamEvent {
    /// (Re)subscribed: events from before this may have been missed, so reconcile.
    Subscribed,
    /// An `executionReport`: the order's new state and, for trades, the fill.
    Execution {
        /// Order state after this report (strategy_id None, mode live).
        order: Order,
        /// Present when the report is a trade.
        fill: Option<Fill>,
    },
    /// The connection dropped; a reconnect (then `Subscribed`) follows.
    Disconnected,
}

/// Stream of [`UserStreamEvent`]s. Ends only when the source gives up (never, for Binance).
pub type UserStream = Pin<Box<dyn futures_core::Stream<Item = UserStreamEvent> + Send>>;

/// A source of the account's user-data stream.
#[async_trait::async_trait]
pub trait UserDataSource: Send + Sync {
    /// Connects and subscribes (errors are returned), then keeps the stream alive, reconnecting
    /// with backoff. The first item is `Subscribed`.
    async fn user_stream(&self) -> Result<UserStream, ExchangeError>;
}

#[derive(Clone)]
struct Params {
    url: String,
    creds: TestnetCredentials,
    time: Arc<TimeSync>,
    timeout: Duration,
}

/// The signed `userDataStream.subscribe.signature` request (params sorted by name).
pub(crate) fn subscribe_request(creds: &TestnetCredentials, timestamp: i64) -> String {
    let payload = format!(
        "apiKey={}&recvWindow={RECV_WINDOW_MS}&timestamp={timestamp}",
        creds.api_key
    );
    let signature = sign_query(creds.api_secret.as_bytes(), &payload);
    serde_json::json!({
        "id": SUBSCRIBE_ID,
        "method": "userDataStream.subscribe.signature",
        "params": {
            "apiKey": creds.api_key,
            "recvWindow": RECV_WINDOW_MS,
            "timestamp": timestamp,
            "signature": signature,
        }
    })
    .to_string()
}

/// Whether `text` is the reply to our subscribe request; Err when it failed.
fn subscribe_reply(text: &str) -> Option<Result<(), ExchangeError>> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("id").and_then(|i| i.as_str()) != Some(SUBSCRIBE_ID) {
        return None;
    }
    if v.get("status").and_then(serde_json::Value::as_u64) == Some(200) {
        return Some(Ok(()));
    }
    let code = v
        .pointer("/error/code")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let msg = v
        .pointer("/error/msg")
        .and_then(|m| m.as_str())
        .unwrap_or("subscribe failed")
        .to_string();
    Some(Err(match code {
        -2014 | -2015 | -1022 => ExchangeError::Auth(msg),
        _ => ExchangeError::Rejected { code, message: msg },
    }))
}

fn is_terminated(text: &str) -> bool {
    let v: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let ev = v.get("event").unwrap_or(&v);
    matches!(
        ev.get("e").and_then(|e| e.as_str()),
        Some("eventStreamTerminated" | "listenKeyExpired")
    )
}

async fn connect_and_subscribe(p: &Params) -> Result<Ws, ExchangeError> {
    let work = async {
        let (mut ws, _) = tokio_tungstenite::connect_async(p.url.as_str())
            .await
            .map_err(|e| ExchangeError::Network(e.to_string()))?;
        let ts = local_now_ms().saturating_add(p.time.current().unwrap_or(0));
        ws.send(Message::text(subscribe_request(&p.creds, ts)))
            .await
            .map_err(|e| ExchangeError::Network(e.to_string()))?;
        while let Some(msg) = ws.next().await {
            let msg = msg.map_err(|e| ExchangeError::Network(e.to_string()))?;
            if let Message::Text(t) = msg {
                if let Some(r) = subscribe_reply(t.as_str()) {
                    return r.map(|()| ws);
                }
            }
        }
        Err(ExchangeError::Disconnected)
    };
    match tokio::time::timeout(p.timeout, work).await {
        Err(_) => Err(ExchangeError::Timeout),
        Ok(r) => r,
    }
}

type Tx = mpsc::Sender<UserStreamEvent>;

enum End {
    Gone,
    Disconnected,
}

async fn read_until_closed(ws: &mut Ws, tx: &Tx) -> End {
    loop {
        let next = tokio::select! {
            _ = tx.closed() => return End::Gone,
            n = tokio::time::timeout(IDLE_TIMEOUT, ws.next()) => n,
        };
        let msg = match next {
            Err(_) | Ok(None) => return End::Disconnected,
            Ok(Some(Err(e))) => {
                tracing::warn!(error = %e, "user stream read error");
                return End::Disconnected;
            }
            Ok(Some(Ok(m))) => m,
        };
        let text = match msg {
            Message::Text(t) => t,
            Message::Close(_) => return End::Disconnected,
            _ => continue,
        };
        if is_terminated(text.as_str()) || super::parse::is_server_shutdown(text.as_str()) {
            // Disconnected → reconnect, then Subscribed → every executor reconciles.
            tracing::info!("user stream terminated by server");
            return End::Disconnected;
        }
        match parse_execution_report(text.as_str()) {
            Ok(Some((order, fill))) => {
                if tx
                    .send(UserStreamEvent::Execution { order, fill })
                    .await
                    .is_err()
                {
                    return End::Gone;
                }
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "undecodable user stream message"),
        }
    }
}

async fn run(first: Ws, p: Params, tx: Tx) {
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
        if tx.send(UserStreamEvent::Disconnected).await.is_err() {
            return;
        }
        ws = loop {
            let delay = backoff.next_delay_ms();
            tracing::info!(delay_ms = delay, "user stream reconnecting");
            tokio::select! {
                _ = tx.closed() => return,
                _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
            }
            match connect_and_subscribe(&p).await {
                Ok(ws) => break ws,
                Err(e) => tracing::warn!(error = %e, "user stream reconnect failed"),
            }
        };
        if tx.send(UserStreamEvent::Subscribed).await.is_err() {
            return;
        }
    }
}

#[async_trait::async_trait]
impl UserDataSource for BinanceTestnet {
    async fn user_stream(&self) -> Result<UserStream, ExchangeError> {
        // Make sure the timestamp offset is fresh before signing.
        self.server_now().await?;
        let cfg = self.config();
        let p = Params {
            url: cfg.ws_api_url.clone(),
            creds: self.credentials().clone(),
            time: Arc::clone(&self.time),
            timeout: Duration::from_millis(cfg.request_timeout_ms),
        };
        let ws = connect_and_subscribe(&p).await?;
        tracing::info!("user stream subscribed");
        let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
        // Cannot fail: the receiver is alive and the channel is empty.
        let _ = tx.try_send(UserStreamEvent::Subscribed);
        tokio::spawn(run(ws, p, tx));
        Ok(Box::pin(ReceiverStream::new(rx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds() -> TestnetCredentials {
        TestnetCredentials {
            api_key: "test-key".into(),
            api_secret: "test-secret".into(),
        }
    }

    #[test]
    fn subscribe_request_is_signed_over_sorted_params() {
        let r: serde_json::Value = serde_json::from_str(&subscribe_request(&creds(), 42)).unwrap();
        assert_eq!(r["method"], "userDataStream.subscribe.signature");
        assert_eq!(r["params"]["timestamp"], 42);
        assert_eq!(r["params"]["apiKey"], "test-key");
        let want = sign_query(
            b"test-secret",
            "apiKey=test-key&recvWindow=5000&timestamp=42",
        );
        assert_eq!(r["params"]["signature"], want.as_str());
        assert!(!r.to_string().contains("test-secret"));
    }

    #[test]
    fn subscribe_replies() {
        let ok =
            format!(r#"{{"id":"{SUBSCRIBE_ID}","status":200,"result":{{"subscriptionId":0}}}}"#);
        assert!(matches!(subscribe_reply(&ok), Some(Ok(()))));
        let bad = format!(
            r#"{{"id":"{SUBSCRIBE_ID}","status":401,"error":{{"code":-2015,"msg":"Invalid API-key"}}}}"#
        );
        assert!(matches!(
            subscribe_reply(&bad),
            Some(Err(ExchangeError::Auth(_)))
        ));
        assert!(subscribe_reply(r#"{"id":"other","status":200}"#).is_none());
        assert!(subscribe_reply("{").is_none());
        assert!(is_terminated(
            r#"{"subscriptionId":0,"event":{"e":"eventStreamTerminated","E":1}}"#
        ));
        assert!(!is_terminated(r#"{"event":{"e":"executionReport"}}"#));
    }

    async fn next(s: &mut ReceiverStream<UserStreamEvent>) -> UserStreamEvent {
        tokio::time::timeout(Duration::from_secs(5), s.next())
            .await
            .unwrap()
            .unwrap()
    }

    /// Local WS server: answers the subscribe, sends one report, drops; the client reconnects.
    #[tokio::test]
    async fn subscribes_streams_and_reconnects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            for _ in 0..2 {
                let (sock, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
                let Some(Ok(Message::Text(req))) = ws.next().await else {
                    return;
                };
                let v: serde_json::Value = serde_json::from_str(req.as_str()).unwrap();
                assert_eq!(v["method"], "userDataStream.subscribe.signature");
                let reply = format!(
                    r#"{{"id":"{}","status":200,"result":{{"subscriptionId":0}}}}"#,
                    v["id"].as_str().unwrap()
                );
                ws.send(Message::text(reply)).await.unwrap();
                let report = include_str!("../../tests/fixtures/exec_report_trade.json");
                ws.send(Message::text(report.trim().to_string()))
                    .await
                    .unwrap();
                let _ = ws.close(None).await;
            }
        });
        let p = Params {
            url,
            creds: creds(),
            time: Arc::default(),
            timeout: Duration::from_secs(5),
        };
        let ws = connect_and_subscribe(&p).await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(run(ws, p, tx));
        let mut s = ReceiverStream::new(rx);
        assert!(matches!(
            next(&mut s).await,
            UserStreamEvent::Execution { fill: Some(_), .. }
        ));
        assert_eq!(next(&mut s).await, UserStreamEvent::Disconnected);
        assert_eq!(next(&mut s).await, UserStreamEvent::Subscribed);
        assert!(matches!(
            next(&mut s).await,
            UserStreamEvent::Execution { .. }
        ));
    }

    /// serverShutdown on a connection that stays open: the client reconnects at once (and the
    /// resubscribe makes the engine reconcile) instead of waiting for the idle timeout.
    #[tokio::test]
    async fn server_shutdown_reconnects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut keep = Vec::new();
            for _ in 0..2 {
                let (sock, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
                let Some(Ok(Message::Text(req))) = ws.next().await else {
                    return;
                };
                let v: serde_json::Value = serde_json::from_str(req.as_str()).unwrap();
                let reply = format!(
                    r#"{{"id":"{}","status":200,"result":{{"subscriptionId":0}}}}"#,
                    v["id"].as_str().unwrap()
                );
                ws.send(Message::text(reply)).await.unwrap();
                ws.send(Message::text(
                    r#"{"subscriptionId":0,"event":{"e":"serverShutdown","E":1}}"#,
                ))
                .await
                .unwrap();
                keep.push(ws); // never closed by the server
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let p = Params {
            url,
            creds: creds(),
            time: Arc::default(),
            timeout: Duration::from_secs(5),
        };
        let ws = connect_and_subscribe(&p).await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(run(ws, p, tx));
        let mut s = ReceiverStream::new(rx);
        assert_eq!(next(&mut s).await, UserStreamEvent::Disconnected);
        assert_eq!(next(&mut s).await, UserStreamEvent::Subscribed);
    }
}
