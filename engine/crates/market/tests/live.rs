//! Live smoke test against Binance public market data. Run with `-- --ignored`.

use std::sync::Arc;
use std::time::Duration;

use makerbook_domain::{Interval, MarketData, Symbol};
use makerbook_market::{BinanceConfig, BinanceMarketData, MarketFeed};

fn md() -> BinanceMarketData {
    BinanceMarketData::new(BinanceConfig::from_env().unwrap()).unwrap()
}

#[tokio::test]
#[ignore = "network: Binance public market data"]
async fn live_rest_endpoints() {
    let md = md();
    let s = Symbol::parse("BTCUSDT").unwrap();

    let snap = md.depth_snapshot(&s, 100).await.unwrap();
    assert!(snap.last_update_id > 0);
    assert!(snap.bids[0].price < snap.asks[0].price);

    let rules = md.symbol_rules(&s).await.unwrap();
    assert!(rules.tick_size > rust_decimal::Decimal::ZERO);

    let end = Interval::H1.align(
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap(),
    );
    let start = end - 5 * Interval::H1.duration_ms();
    let candles = md.klines(&s, Interval::H1, start, end, 1000).await.unwrap();
    assert_eq!(candles.len(), 5);
    assert!(candles
        .iter()
        .all(|c| c.closed && c.open_time_ms >= start && c.open_time_ms < end));
    assert!(candles
        .windows(2)
        .all(|w| w[0].open_time_ms < w[1].open_time_ms));
}

#[tokio::test]
#[ignore = "network: Binance public market data"]
async fn live_feed_syncs() {
    let s = Symbol::parse("BTCUSDT").unwrap();
    let h = MarketFeed::start(Arc::new(md()), s, Interval::M1)
        .await
        .unwrap();
    let mut rx = h.top_of_book();
    let tob = tokio::time::timeout(Duration::from_secs(30), rx.wait_for(Option::is_some))
        .await
        .expect("no synced top of book within 30 s")
        .unwrap()
        .clone()
        .unwrap();
    assert!(tob.bid.price < tob.ask.price);
    let (bids, asks) = h.depth(10);
    assert_eq!(bids.len(), 10);
    assert_eq!(asks.len(), 10);
    h.shutdown().await;
}
