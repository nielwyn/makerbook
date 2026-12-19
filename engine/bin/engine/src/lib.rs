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
pub mod metrics;
pub mod runtime;
pub mod server;

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

pub use config::EngineConfig;
pub use credentials::{
    default_factory, ApiCredentials, Credentials, ExchangeFactory, LiveExchange, SwitchableExchange,
};
pub use events::EventBus;
pub use makerbook_domain::{FeeSchedule, MarketData};
pub use makerbook_exec::{Clock, SystemClock};
pub use metrics::{serve_metrics, EngineMetrics};
pub use runtime::Engine;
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

/// Serves the engine on an already-bound listener (tests bind 127.0.0.1:0).
pub async fn serve_with_listener(
    engine: Arc<Engine>,
    listener: tokio::net::TcpListener,
    shutdown: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let addr = listener.local_addr()?;
    tracing::info!(%addr, run_id = engine.bus.run_id(), live_enabled = engine.config.live_enabled, "engine listening");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tonic::transport::Server::builder()
        .add_service(engine.service())
        .serve_with_incoming_shutdown(incoming, shutdown)
        .await?;
    tracing::info!("engine server stopped");
    Ok(())
}
