//! Tails a live Binance market feed: `tail <SYMBOL> <interval> <secs>`.
//!
//! Prints the top of book once per second and every closed candle. Exits non-zero if any
//! second had no synced top of book with bid < ask.

use std::process::ExitCode;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use makerbook_domain::{Interval, Symbol};
use makerbook_market::{BinanceConfig, BinanceMarketData, MarketFeed};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("MAKERBOOK_LOG").unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    match run().await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

async fn run() -> Result<bool, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [symbol, interval, secs] = args.as_slice() else {
        return Err("usage: tail <SYMBOL> <interval> <secs>".into());
    };
    let symbol = Symbol::parse(symbol)?;
    let interval = Interval::from_str(interval)?;
    let secs: u64 = secs.parse()?;

    let md = BinanceMarketData::new(BinanceConfig::from_env()?)?;
    let feed = MarketFeed::start(Arc::new(md), symbol, interval).await?;
    let tob = feed.top_of_book();
    let mut candles = feed.subscribe_candles();

    // Give the book a moment to sync before the first sample.
    let mut first = tob.clone();
    let _ = tokio::time::timeout(Duration::from_secs(10), first.wait_for(Option::is_some)).await;

    let mut ok = true;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.tick().await;
    for i in 1..=secs {
        loop {
            tokio::select! {
                _ = tick.tick() => break,
                c = candles.recv() => if let Ok(c) = c {
                    println!(
                        "candle {} {} open_ms={} o={} h={} l={} c={} v={}",
                        c.symbol, c.interval, c.open_time_ms, c.open, c.high, c.low, c.close, c.volume
                    );
                },
            }
        }
        match tob.borrow().clone() {
            Some(t) if t.bid.price < t.ask.price => println!(
                "{i:>3}s {} bid {} x {} | ask {} x {} | mid {}",
                t.symbol,
                t.bid.price,
                t.bid.qty,
                t.ask.price,
                t.ask.qty,
                t.mid()
            ),
            other => {
                ok = false;
                println!("{i:>3}s not synced: {other:?}");
            }
        }
    }
    feed.shutdown().await;
    Ok(ok)
}
