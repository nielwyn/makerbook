//! makerbook engine core: the tonic gRPC server that wires market data, strategies, risk,
//! paper and live (testnet) execution and backtests together. `main.rs` only parses CLI/env, sets up tracing
//! and calls [`serve`].
#![forbid(unsafe_code)]
#![warn(missing_docs)]

/// Generated protobuf / gRPC types for `makerbook.engine.v1`.
#[allow(missing_docs, clippy::all, clippy::pedantic)]
pub mod pb {
    tonic::include_proto!("makerbook.engine.v1");
}

pub mod backtest_svc;
pub mod config;
pub mod convert;
pub mod credentials;
pub mod events;
pub mod mainnet;
pub mod metrics;
pub mod runtime;
pub mod server;

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

pub use config::EngineConfig;
pub use credentials::{
    default_factory, ApiCredentials, Credentials, ExchangeFactory, LiveExchange, SwitchableExchange,
};
pub use events::EventBus;
pub use makerbook_domain::{FeeSchedule, MarketData};
pub use makerbook_exec::{Clock, SystemClock};
pub use metrics::{serve_metrics, EngineMetrics};
pub use runtime::{Engine, SHUTDOWN_STOP_MESSAGE};
pub use server::EngineGrpc;

/// Binds `listen` and serves the engine until `shutdown` resolves.
pub async fn serve(
    engine: Arc<Engine>,
    listen: SocketAddr,
    shutdown: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|e| anyhow::anyhow!("bind {listen}: {e}"))?;
    serve_with_listener(engine, listener, shutdown).await
}

/// After shutdown starts and the server streams are closed, the server gets this long to
/// finish before [`serve_with_listener`] returns anyway (D-004).
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// Serves the engine on an already-bound listener (tests bind 127.0.0.1:0).
///
/// When `shutdown` resolves, every open StreamMarket / StreamEvents is ended with UNAVAILABLE
/// ([`Engine::close_streams`]) so the graceful shutdown can complete; if the server still has
/// not stopped [`SHUTDOWN_GRACE`] later, this returns anyway and logs what was pending.
pub async fn serve_with_listener(
    engine: Arc<Engine>,
    listener: tokio::net::TcpListener,
    shutdown: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let addr = listener.local_addr()?;
    tracing::info!(%addr, run_id = engine.bus.run_id(), live_enabled = engine.config.live_enabled, "engine listening");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let (started, started_rx) = tokio::sync::oneshot::channel::<()>();
    let closer = Arc::clone(&engine);
    let shutdown = async move {
        shutdown.await;
        closer.close_streams();
        let _ = started.send(());
    };
    let server = tonic::transport::Server::builder()
        .add_service(engine.service())
        .serve_with_incoming_shutdown(incoming, shutdown);
    let deadline = async move {
        match started_rx.await {
            Ok(()) => tokio::time::sleep(SHUTDOWN_GRACE).await,
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        r = server => r?,
        () = deadline => {
            let (market, events) = engine.open_streams();
            tracing::warn!(
                grace_s = SHUTDOWN_GRACE.as_secs(),
                open_market_streams = market,
                open_event_streams = events,
                "server did not stop in time after shutdown; exiting anyway"
            );
            return Ok(());
        }
    }
    tracing::info!("engine server stopped");
    Ok(())
}
