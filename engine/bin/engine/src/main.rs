//! makerbook-engine binary: parses CLI/env, sets up tracing, serves gRPC until SIGINT/SIGTERM.
#![forbid(unsafe_code)]

use std::sync::Arc;

use anyhow::Context;
use makerbook_engine::{serve, Engine, EngineConfig, SystemClock};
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
    MAKERBOOK_DATA_DIR           historical data dir (./data)
    MAKERBOOK_EVENT_BUFFER       events kept for resume (10000)
    MAKERBOOK_LOG                log filter (info)
    MAKERBOOK_LOG_FORMAT         json | text (json)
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
    let md = BinanceMarketData::new(BinanceConfig::from_env()?)?;
    if live && !config.live_enabled {
        tracing::warn!("--live given but MAKERBOOK_LIVE_ENABLED is not true; live mode stays off");
    }
    let listen = config.listen;
    let engine = Engine::new(config, Arc::new(md), Arc::new(SystemClock));
    let shutdown_engine = Arc::clone(&engine);
    let shutdown = async move {
        shutdown_signal().await;
        tracing::info!("shutdown signal received");
        let (canceled, stopped) = shutdown_engine.halt("engine shutdown").await;
        tracing::info!(canceled, stopped, "engine halted for shutdown");
    };
    serve(engine, listen, shutdown).await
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
    }
}
