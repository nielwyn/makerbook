//! Prometheus metrics of the engine and a minimal HTTP/1.1 `/metrics` responder.
//!
//! Floats in this file are metric values (seconds, counts), never money.
//! Labels are bounded: modes, statuses, liquidity, reject codes and the configured streams.

use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;

use makerbook_domain::{Fill, Order};
use makerbook_market::WsObserver;
use prometheus::{
    Encoder, Histogram, HistogramOpts, IntCounterVec, IntGauge, IntGaugeVec, Opts, Registry,
    TextEncoder,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Buckets of `makerbook_tick_to_order_seconds` (0.5 ms … 1 s).
const TICK_BUCKETS: &[f64] = &[
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0,
];
/// Buckets of `makerbook_ws_lag_seconds` (1 ms … 10 s).
const LAG_BUCKETS: &[f64] = &[
    0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];
/// A scrape request must arrive within this time.
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Largest request head we read.
const MAX_REQUEST: usize = 8 * 1024;

/// Every engine metric, registered in its own [`Registry`]. Cheap to clone (shared handles).
#[derive(Clone)]
pub struct EngineMetrics {
    registry: Registry,
    /// Closed candle received → executor submit returned.
    pub tick_to_order: Histogram,
    /// Local receive time − Binance event time `E`.
    pub ws_lag: Histogram,
    /// Market WebSocket reconnects by stream.
    pub ws_reconnects: IntCounterVec,
    /// Order updates by mode and status.
    pub orders: IntCounterVec,
    /// Fills by mode and liquidity.
    pub fills: IntCounterVec,
    /// Rejected signals by code.
    pub risk_rejections: IntCounterVec,
    /// Seq of the last published event.
    pub event_seq: IntGauge,
    /// Kill switch: 1 = halted.
    pub halted: IntGauge,
    /// Strategies currently running.
    pub strategies_running: IntGauge,
    /// Engine clock (unix seconds) of the last market event per feed (`<venue>/<symbol>`).
    pub market_last_event: IntGaugeVec,
}

impl std::fmt::Debug for EngineMetrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineMetrics").finish_non_exhaustive()
    }
}

impl Default for EngineMetrics {
    fn default() -> Self {
        Self::new()
    }
}

fn histogram(reg: &Registry, name: &str, help: &str, buckets: &[f64]) -> Histogram {
    let h = Histogram::with_opts(HistogramOpts::new(name, help).buckets(buckets.to_vec()))
        .expect("static histogram options are valid");
    reg.register(Box::new(h.clone()))
        .expect("metric names are unique");
    h
}

fn counter_vec(reg: &Registry, name: &str, help: &str, labels: &[&str]) -> IntCounterVec {
    let c = IntCounterVec::new(Opts::new(name, help), labels)
        .expect("static counter options are valid");
    reg.register(Box::new(c.clone()))
        .expect("metric names are unique");
    c
}

fn gauge_vec(reg: &Registry, name: &str, help: &str, labels: &[&str]) -> IntGaugeVec {
    let g =
        IntGaugeVec::new(Opts::new(name, help), labels).expect("static gauge options are valid");
    reg.register(Box::new(g.clone()))
        .expect("metric names are unique");
    g
}

fn gauge(reg: &Registry, name: &str, help: &str) -> IntGauge {
    let g = IntGauge::new(name, help).expect("static gauge options are valid");
    reg.register(Box::new(g.clone()))
        .expect("metric names are unique");
    g
}

impl EngineMetrics {
    /// A fresh registry with every engine metric registered.
    pub fn new() -> Self {
        let r = Registry::new();
        Self {
            tick_to_order: histogram(
                &r,
                "makerbook_tick_to_order_seconds",
                "Closed candle received to executor submit returned, seconds.",
                TICK_BUCKETS,
            ),
            ws_lag: histogram(
                &r,
                "makerbook_ws_lag_seconds",
                "Local receive time minus Binance event time, seconds.",
                LAG_BUCKETS,
            ),
            ws_reconnects: counter_vec(
                &r,
                "makerbook_ws_reconnects_total",
                "Market-data WebSocket reconnects.",
                &["stream"],
            ),
            orders: counter_vec(
                &r,
                "makerbook_orders_total",
                "Order updates by mode and status.",
                &["mode", "status"],
            ),
            fills: counter_vec(
                &r,
                "makerbook_fills_total",
                "Fills by mode and liquidity.",
                &["mode", "liquidity"],
            ),
            risk_rejections: counter_vec(
                &r,
                "makerbook_risk_rejections_total",
                "Rejected signals by code.",
                &["code"],
            ),
            event_seq: gauge(&r, "makerbook_event_seq", "Seq of the last engine event."),
            halted: gauge(&r, "makerbook_halted", "1 when the kill switch is engaged."),
            strategies_running: gauge(
                &r,
                "makerbook_strategies_running",
                "Strategies currently running.",
            ),
            market_last_event: gauge_vec(
                &r,
                "makerbook_market_last_event_timestamp_seconds",
                "Unix time (s) the engine last received a trade, depth update or candle, per feed.",
                &["feed"],
            ),
            registry: r,
        }
    }

    /// The registry holding every engine metric.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Counts one order update.
    pub fn on_order(&self, o: &Order) {
        self.orders
            .with_label_values(&[o.mode.as_str(), o.status.as_str()])
            .inc();
    }

    /// Counts one fill.
    pub fn on_fill(&self, f: &Fill) {
        self.fills
            .with_label_values(&[f.mode.as_str(), f.liquidity.as_str()])
            .inc();
    }

    /// Counts one rejected signal.
    pub fn on_rejection(&self, code: &str) {
        self.risk_rejections.with_label_values(&[code]).inc();
    }

    /// Records that `feed` (`<venue>/<symbol lowercase>`, bounded) delivered a market event
    /// at engine time `now_ms`.
    pub fn on_market_event(&self, feed: &str, now_ms: i64) {
        self.market_last_event
            .with_label_values(&[feed])
            .set(now_ms.div_euclid(1000));
    }

    /// Records the time from candle receipt to submit return.
    pub fn observe_tick_to_order(&self, elapsed: Duration) {
        self.tick_to_order.observe(elapsed.as_secs_f64());
    }
}

impl WsObserver for EngineMetrics {
    fn on_lag_ms(&self, ms: i64) {
        // Clock skew can make this negative; clamp so the histogram stays meaningful.
        let ms = u32::try_from(ms.max(0)).unwrap_or(u32::MAX);
        self.ws_lag.observe(f64::from(ms) / 1000.0);
    }

    fn on_reconnect(&self, stream: &str) {
        self.ws_reconnects.with_label_values(&[stream]).inc();
    }
}

/// Text exposition of every metric in `registry`.
pub fn render(registry: &Registry) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Err(e) = TextEncoder::new().encode(&registry.gather(), &mut buf) {
        tracing::warn!(error = %e, "metrics encode failed");
    }
    buf
}

/// Serves `GET /metrics` (Prometheus text format) on `addr` until `shutdown` resolves.
/// Every other path is 404, every other method 405.
pub async fn serve_metrics(
    addr: SocketAddr,
    registry: Registry,
    shutdown: impl Future<Output = ()>,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr).await?;
    serve_metrics_on(listener, registry, shutdown).await
}

/// Like [`serve_metrics`] on an already-bound listener (tests bind 127.0.0.1:0).
pub async fn serve_metrics_on(
    listener: TcpListener,
    registry: Registry,
    shutdown: impl Future<Output = ()>,
) -> std::io::Result<()> {
    tracing::info!(addr = %listener.local_addr()?, "metrics listening");
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            r = listener.accept() => match r {
                Ok((stream, _)) => {
                    let registry = registry.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle(stream, &registry).await {
                            tracing::debug!(error = %e, "metrics connection error");
                        }
                    });
                }
                Err(e) => tracing::warn!(error = %e, "metrics accept failed"),
            },
        }
    }
    tracing::info!("metrics server stopped");
    Ok(())
}

/// Reads one request head and answers it; the connection is closed afterwards.
async fn handle(mut stream: TcpStream, registry: &Registry) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let read = async {
        loop {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(chunk.get(..n).unwrap_or_default());
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= MAX_REQUEST {
                break;
            }
        }
        Ok::<(), std::io::Error>(())
    };
    match tokio::time::timeout(READ_TIMEOUT, read).await {
        Ok(r) => r?,
        Err(_) => return Ok(()),
    }
    let head = String::from_utf8_lossy(&buf);
    let mut parts = head.lines().next().unwrap_or_default().split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let path = target.split('?').next().unwrap_or("");
    let (status, ctype, body) = match (method, path) {
        ("GET", "/metrics") => (
            "200 OK",
            "text/plain; version=0.0.4; charset=utf-8",
            render(registry),
        ),
        (_, "/metrics") => (
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            b"method not allowed\n".to_vec(),
        ),
        _ => (
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"not found\n".to_vec(),
        ),
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    const NAMES: &[&str] = &[
        "makerbook_tick_to_order_seconds",
        "makerbook_ws_lag_seconds",
        "makerbook_ws_reconnects_total",
        "makerbook_orders_total",
        "makerbook_fills_total",
        "makerbook_risk_rejections_total",
        "makerbook_event_seq",
        "makerbook_halted",
        "makerbook_strategies_running",
        "makerbook_market_last_event_timestamp_seconds",
    ];

    async fn get(addr: SocketAddr, req: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    /// Labelled vectors only show up once a child exists; touch one of each.
    fn touch(m: &EngineMetrics) {
        m.ws_reconnects.with_label_values(&["btcusdt@trade"]).inc();
        m.orders.with_label_values(&["paper", "new"]).inc();
        m.fills.with_label_values(&["paper", "maker"]).inc();
        m.on_rejection("max_order");
        m.on_market_event("public/btcusdt", 1_700_000_000_000);
    }

    #[test]
    fn new_registers_everything_and_observer_records() {
        let m = EngineMetrics::new();
        touch(&m);
        m.on_lag_ms(250);
        m.on_lag_ms(-5);
        m.on_reconnect("btcusdt@trade");
        m.observe_tick_to_order(Duration::from_millis(2));
        assert_eq!(m.ws_lag.get_sample_count(), 2);
        assert!((m.ws_lag.get_sample_sum() - 0.25).abs() < 1e-9);
        assert_eq!(
            m.ws_reconnects.with_label_values(&["btcusdt@trade"]).get(),
            2
        );
        assert_eq!(m.tick_to_order.get_sample_count(), 1);
        m.on_market_event("testnet/btcusdt", 1_700_000_001_999);
        assert_eq!(
            m.market_last_event
                .with_label_values(&["testnet/btcusdt"])
                .get(),
            1_700_000_001
        );
        let text = String::from_utf8(render(m.registry())).unwrap();
        for n in NAMES {
            assert!(text.contains(n), "missing {n} in\n{text}");
        }
        // Clones share the same collectors.
        let c = m.clone();
        c.halted.set(1);
        assert_eq!(m.halted.get(), 1);
    }

    #[tokio::test]
    async fn serves_metrics_and_404s_other_paths() {
        let m = EngineMetrics::new();
        touch(&m);
        m.halted.set(1);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stop_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(serve_metrics_on(
            listener,
            m.registry().clone(),
            async move {
                let _ = stop_rx.await;
            },
        ));

        let ok = get(addr, "GET /metrics HTTP/1.1\r\nHost: x\r\n\r\n").await;
        assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"), "{ok}");
        assert!(ok.contains("Content-Type: text/plain; version=0.0.4"));
        for n in NAMES {
            assert!(ok.contains(n), "missing {n}");
        }
        assert!(ok.contains("makerbook_halted 1"));

        let nf = get(addr, "GET /other HTTP/1.1\r\nHost: x\r\n\r\n").await;
        assert!(nf.starts_with("HTTP/1.1 404 Not Found\r\n"), "{nf}");
        assert!(!nf.contains("makerbook_"));
        let root = get(addr, "GET / HTTP/1.1\r\n\r\n").await;
        assert!(root.starts_with("HTTP/1.1 404"));
        let post = get(addr, "POST /metrics HTTP/1.1\r\n\r\n").await;
        assert!(post.starts_with("HTTP/1.1 405"));

        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn serve_metrics_binds_addr_and_stops() {
        let addr = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap();
        let m = EngineMetrics::new();
        let (stop, stop_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(serve_metrics(addr, m.registry().clone(), async move {
            let _ = stop_rx.await;
        }));
        let mut body = String::new();
        for _ in 0..50 {
            if let Ok(mut s) = TcpStream::connect(addr).await {
                s.write_all(b"GET /metrics HTTP/1.1\r\n\r\n").await.unwrap();
                s.read_to_string(&mut body).await.unwrap();
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(body.contains("makerbook_event_seq 0"), "{body}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        // Busy address → error.
        let busy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let taken = busy.local_addr().unwrap();
        assert!(serve_metrics(taken, m.registry().clone(), async {})
            .await
            .is_err());
    }
}
