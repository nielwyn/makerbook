//! makerbook-engine binary: parses CLI/env, sets up tracing, serves gRPC until SIGINT/SIGTERM,
//! then shuts down without cancelling live orders (only Halt cancels).
#![forbid(unsafe_code)]

use std::sync::Arc;

use anyhow::Context;
use makerbook_engine::{
    default_factory, metrics::serve_metrics_on, serve, Engine, EngineConfig, EngineMetrics,
    SystemClock,
};
use makerbook_market::{BinanceConfig, BinanceMarketData};
use tracing_subscriber::EnvFilter;

const HELP: &str = "\
makerbook-engine — makerbook trading engine (gRPC)

USAGE:
    makerbook-engine [--live]

OPTIONS:
    --live      Allow MODE_LIVE strategies (also needs MAKERBOOK_LIVE_ENABLED=true).
                Default: paper only.
    -h, --help  Print this help.

ENVIRONMENT:
    MAKERBOOK_ENGINE_LISTEN      gRPC listen address (127.0.0.1:50051)
    MAKERBOOK_LIVE_ENABLED       live gate part 2 (false)
    MAKERBOOK_FEE_MAKER_BPS      default maker fee in bps (10)
    MAKERBOOK_FEE_TAKER_BPS      default taker fee in bps (10)
    MAKERBOOK_BINANCE_WS_URL     public market-data WebSocket (wss://stream.binance.com:9443)
    MAKERBOOK_BINANCE_REST_URL   public market-data REST (https://api.binance.com)
    MAKERBOOK_BINANCE_TESTNET_REST_URL  live trading REST, testnet only
                                 (https://testnet.binance.vision)
    MAKERBOOK_BINANCE_TESTNET_WS_URL    live market-data WebSocket, testnet only
                                 (wss://stream.testnet.binance.vision)
    MAKERBOOK_VENUE              live venue: testnet | mainnet (testnet)
    MAKERBOOK_ALLOW_MAINNET      must be 1 for VENUE=mainnet (REAL MONEY), else refuse to start
    MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE  lower the compiled 25 USDT mainnet cap (unset = 25)
    MAKERBOOK_DATA_DIR           historical data dir (./data)
    MAKERBOOK_EVENT_BUFFER       events kept for resume (10000)
    MAKERBOOK_BACKFILL_CANDLES   closed candles sent first on each StreamMarket
                                 (500; max 1000; 0 = off)
    MAKERBOOK_LOG                log filter (info)
    MAKERBOOK_LOG_FORMAT         json | text (json)
    MAKERBOOK_METRICS_LISTEN     Prometheus GET /metrics address (unset = off)
";

enum Cli {
    Help,
    Run { live: bool },
}

fn parse_args(args: impl Iterator<Item = String>) -> anyhow::Result<Cli> {
    let mut live = false;
    for a in args {
        match a.as_str() {
            "--live" => live = true,
            "-h" | "--help" => return Ok(Cli::Help),
            other => anyhow::bail!("unknown argument {other:?} (see --help)"),
        }
    }
    Ok(Cli::Run { live })
}

fn init_tracing() -> anyhow::Result<()> {
    let filter =
        EnvFilter::try_new(std::env::var("MAKERBOOK_LOG").unwrap_or_else(|_| "info".into()))
            .context("MAKERBOOK_LOG")?;
    let format = std::env::var("MAKERBOOK_LOG_FORMAT").unwrap_or_else(|_| "json".into());
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    match format.as_str() {
        "json" => builder.json().init(),
        "text" => builder.init(),
        other => anyhow::bail!("MAKERBOOK_LOG_FORMAT: expected json|text, got {other:?}"),
    }
    Ok(())
}

/// MAKERBOOK_METRICS_LISTEN: unset or empty = no metrics listener.
fn metrics_listen(value: Option<String>) -> anyhow::Result<Option<std::net::SocketAddr>> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(s) => s
            .parse()
            .map(Some)
            .with_context(|| format!("MAKERBOOK_METRICS_LISTEN: invalid address {s:?}")),
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "SIGTERM handler unavailable; using Ctrl-C only");
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let live = match parse_args(std::env::args().skip(1))? {
        Cli::Help => {
            print!("{HELP}");
            return Ok(());
        }
        Cli::Run { live } => live,
    };
    init_tracing()?;
    let config = EngineConfig::from_env(live)?;
    let metrics_addr = metrics_listen(std::env::var("MAKERBOOK_METRICS_LISTEN").ok())?;
    let metrics = EngineMetrics::new();
    let md = BinanceMarketData::new(BinanceConfig::from_env()?)?
        .with_ws_observer(Arc::new(metrics.clone()));
    if live && !config.live_enabled {
        tracing::warn!("--live given but MAKERBOOK_LIVE_ENABLED is not true; live mode stays off");
    }
    if config.venue.is_mainnet() {
        tracing::warn!(
            cap_quote = %config.mainnet_max_at_risk_quote,
            "VENUE = MAINNET (REAL MONEY): live orders go to Binance spot mainnet"
        );
    }
    let listen = config.listen;
    let venue = config.venue;
    let engine = Engine::new_with_metrics(
        config,
        Arc::new(md),
        Arc::new(SystemClock),
        default_factory(venue),
        metrics.clone(),
    );
    // Fires once shutdown starts so the metrics listener stops with the gRPC server.
    let (metrics_stop, metrics_stop_rx) = tokio::sync::oneshot::channel::<()>();
    let metrics_task = match metrics_addr {
        Some(addr) => {
            let registry = metrics.registry().clone();
            // Bind now so a bad or busy address fails startup.
            let listener = tokio::net::TcpListener::bind(addr)
                .await
                .with_context(|| format!("bind metrics {addr}"))?;
            Some(tokio::spawn(async move {
                let stop = async move {
                    let _ = metrics_stop_rx.await;
                };
                if let Err(e) = serve_metrics_on(listener, registry, stop).await {
                    tracing::error!(error = %e, %addr, "metrics listener failed");
                }
            }))
        }
        None => None,
    };
    let shutdown_engine = Arc::clone(&engine);
    let shutdown = async move {
        shutdown_signal().await;
        let _ = metrics_stop.send(());
        tracing::info!("shutdown signal received");
        // Not a halt: live orders stay open on the exchange and are owned again on restart.
        // Ends with every open server stream closed, so tonic's graceful shutdown completes
        // (bounded by makerbook_engine::SHUTDOWN_GRACE in serve).
        shutdown_engine.shutdown().await;
    };
    let result = serve(engine, listen, shutdown).await;
    if let Some(t) = metrics_task {
        t.abort();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> impl Iterator<Item = String> {
        v.iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn parses_flags() {
        assert!(matches!(
            parse_args(args(&[])).unwrap(),
            Cli::Run { live: false }
        ));
        assert!(matches!(
            parse_args(args(&["--live"])).unwrap(),
            Cli::Run { live: true }
        ));
        assert!(matches!(parse_args(args(&["--help"])).unwrap(), Cli::Help));
        assert!(matches!(parse_args(args(&["-h"])).unwrap(), Cli::Help));
        assert!(parse_args(args(&["--mainnet"])).is_err());
        assert!(HELP.contains("--live"));
        assert!(HELP.contains("MAKERBOOK_METRICS_LISTEN"));
        assert!(HELP.contains("MAKERBOOK_BINANCE_TESTNET_REST_URL"));
        assert!(HELP.contains("MAKERBOOK_BINANCE_TESTNET_WS_URL"));
        assert!(HELP.contains("MAKERBOOK_BACKFILL_CANDLES"));
        assert!(HELP.contains("MAKERBOOK_VENUE") && HELP.contains("MAKERBOOK_ALLOW_MAINNET"));
    }

    #[test]
    fn metrics_listen_is_optional() {
        assert_eq!(metrics_listen(None).unwrap(), None);
        assert_eq!(metrics_listen(Some(" ".into())).unwrap(), None);
        assert_eq!(
            metrics_listen(Some("127.0.0.1:9100".into()))
                .unwrap()
                .map(|a| a.port()),
            Some(9100)
        );
        assert!(metrics_listen(Some("nope".into())).is_err());
    }
}
