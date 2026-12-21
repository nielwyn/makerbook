//! MarketFeed against a scripted fake MarketData (no network).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use makerbook_domain::{
    BookLevel, BookSnapshot, Candle, DepthUpdate, ExchangeError, Interval, MarketData, MarketEvent,
    MarketStream, StreamKind, Symbol, SymbolRules, TopOfBook, Trade, TsMs,
};
use makerbook_market::binance::parse::{parse_depth_snapshot, parse_stream_message};
use makerbook_market::{MarketFeed, MarketFeedHandle};
use rust_decimal_macros::dec;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

type Item = Result<MarketEvent, ExchangeError>;

const WAIT: Duration = Duration::from_secs(10);

struct Fake {
    stream: Mutex<Option<mpsc::Receiver<Item>>>,
    snapshots: Mutex<VecDeque<Result<BookSnapshot, ExchangeError>>>,
    snapshot_calls: AtomicUsize,
    subscribed: Mutex<Vec<StreamKind>>,
}

#[async_trait::async_trait]
impl MarketData for Fake {
    fn exchange(&self) -> &'static str {
        "binance"
    }
    async fn subscribe(
        &self,
        _: &Symbol,
        streams: &[StreamKind],
    ) -> Result<MarketStream, ExchangeError> {
        *self.subscribed.lock().unwrap() = streams.to_vec();
        let rx = self.stream.lock().unwrap().take().expect("subscribed once");
        Ok(Box::pin(ReceiverStream::new(rx)))
    }
    async fn depth_snapshot(&self, _: &Symbol, _: u16) -> Result<BookSnapshot, ExchangeError> {
        self.snapshot_calls.fetch_add(1, Ordering::SeqCst);
        self.snapshots
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ExchangeError::Network("no snapshot scripted".into())))
    }
    async fn klines(
        &self,
        _: &Symbol,
        _: Interval,
        _: TsMs,
        _: TsMs,
        _: u16,
    ) -> Result<Vec<Candle>, ExchangeError> {
        Ok(vec![])
    }
    async fn symbol_rules(&self, _: &Symbol) -> Result<SymbolRules, ExchangeError> {
        Err(ExchangeError::Unsupported("fake"))
    }
}

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").unwrap()
}

fn fixture_snapshot() -> BookSnapshot {
    parse_depth_snapshot(&btc(), include_str!("fixtures/depth_snapshot.json")).unwrap()
}

fn fixture_diff() -> MarketEvent {
    parse_stream_message(include_str!("fixtures/depth_update.json"))
        .unwrap()
        .unwrap()
}

fn snapshot(id: u64, bid: &str, ask: &str) -> BookSnapshot {
    BookSnapshot {
        symbol: btc(),
        last_update_id: id,
        bids: vec![BookLevel {
            price: bid.parse().unwrap(),
            qty: dec!(1),
        }],
        asks: vec![BookLevel {
            price: ask.parse().unwrap(),
            qty: dec!(1),
        }],
    }
}

fn diff(first: u64, last: u64, ts_ms: TsMs) -> MarketEvent {
    MarketEvent::Depth(DepthUpdate {
        symbol: btc(),
        first_update_id: first,
        final_update_id: last,
        bids: vec![],
        asks: vec![],
        ts_ms,
    })
}

async fn start(
    snapshots: Vec<Result<BookSnapshot, ExchangeError>>,
    interval: Interval,
) -> (Arc<Fake>, mpsc::Sender<Item>, MarketFeedHandle) {
    let (tx, rx) = mpsc::channel(64);
    let fake = Arc::new(Fake {
        stream: Mutex::new(Some(rx)),
        snapshots: Mutex::new(snapshots.into()),
        snapshot_calls: AtomicUsize::new(0),
        subscribed: Mutex::new(vec![]),
    });
    let md: Arc<dyn MarketData> = fake.clone();
    let handle = MarketFeed::start(md, btc(), interval).await.unwrap();
    (fake, tx, handle)
}

async fn wait_tob(
    h: &MarketFeedHandle,
    pred: impl FnMut(&Option<TopOfBook>) -> bool,
) -> Option<TopOfBook> {
    let mut rx = h.top_of_book();
    let v = tokio::time::timeout(WAIT, rx.wait_for(pred))
        .await
        .expect("timed out waiting for top of book")
        .expect("feed stopped")
        .clone();
    v
}

#[tokio::test]
async fn tob_after_sync() {
    let (fake, tx, h) = start(vec![Ok(fixture_snapshot())], Interval::M1).await;
    assert_eq!(
        *fake.subscribed.lock().unwrap(),
        vec![
            StreamKind::Trades,
            StreamKind::Depth,
            StreamKind::Candles(Interval::M1)
        ]
    );
    assert!(h.top_of_book().borrow().is_none());
    tx.send(Ok(fixture_diff())).await.unwrap();
    let tob = wait_tob(&h, Option::is_some).await.unwrap();
    assert_eq!(tob.bid.price, dec!(36999.90));
    assert_eq!(tob.bid.qty, dec!(1.200));
    assert_eq!(tob.ask.price, dec!(37000.20));
    assert_eq!(tob.ask.qty, dec!(0.500));
    assert_eq!(tob.ts_ms, 1700000000200);
    assert!(tob.bid.price < tob.ask.price);
    let (bids, asks) = h.depth(5);
    assert_eq!(bids.len(), 1);
    assert_eq!(asks.len(), 1);
    assert_eq!(fake.snapshot_calls.load(Ordering::SeqCst), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn gap_fetches_second_snapshot() {
    let (fake, tx, h) = start(
        vec![
            Ok(snapshot(1000, "100", "101")),
            Ok(snapshot(1012, "200", "201")),
        ],
        Interval::M1,
    )
    .await;
    tx.send(Ok(diff(1001, 1005, 1))).await.unwrap();
    wait_tob(&h, |t| t.as_ref().is_some_and(|t| t.bid.price == dec!(100))).await;
    // Gap: 1006..=1009 missing.
    tx.send(Ok(diff(1010, 1011, 2))).await.unwrap();
    tx.send(Ok(diff(1012, 1015, 3))).await.unwrap();
    let tob = wait_tob(&h, |t| t.as_ref().is_some_and(|t| t.bid.price == dec!(200)))
        .await
        .unwrap();
    assert_eq!(tob.ask.price, dec!(201));
    assert_eq!(fake.snapshot_calls.load(Ordering::SeqCst), 2);
    h.shutdown().await;
}

#[tokio::test]
async fn disconnect_resyncs() {
    let (fake, tx, h) = start(
        vec![
            Ok(snapshot(1000, "100", "101")),
            Ok(snapshot(5000, "300", "301")),
        ],
        Interval::M1,
    )
    .await;
    let mut resyncs = h.resyncs();
    tx.send(Ok(diff(1001, 1002, 1))).await.unwrap();
    wait_tob(&h, Option::is_some).await;
    // First sync: one bump.
    tokio::time::timeout(WAIT, resyncs.wait_for(|n| *n == 1))
        .await
        .unwrap()
        .unwrap();
    tx.send(Err(ExchangeError::Disconnected)).await.unwrap();
    wait_tob(&h, Option::is_none).await;
    assert_eq!(*resyncs.borrow(), 2, "the outage bumps");
    assert_eq!(h.depth(5), (vec![], vec![]));
    tx.send(Ok(diff(5001, 5003, 9))).await.unwrap();
    let tob = wait_tob(&h, Option::is_some).await.unwrap();
    assert_eq!(tob.bid.price, dec!(300));
    assert_eq!(tob.ts_ms, 9);
    assert_eq!(*resyncs.borrow(), 3, "the resync bumps");
    assert_eq!(fake.snapshot_calls.load(Ordering::SeqCst), 2);
    h.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn failed_snapshot_is_retried() {
    let (fake, tx, h) = start(
        vec![
            Err(ExchangeError::Network("boom".into())),
            Ok(snapshot(1000, "100", "101")),
        ],
        Interval::M1,
    )
    .await;
    tx.send(Ok(diff(1001, 1002, 1))).await.unwrap();
    let tob = wait_tob(&h, Option::is_some).await.unwrap();
    assert_eq!(tob.bid.price, dec!(100));
    assert_eq!(fake.snapshot_calls.load(Ordering::SeqCst), 2);
    h.shutdown().await;
}

fn one_minute(open_ms: TsMs, close: &str, closed: bool) -> MarketEvent {
    let c: rust_decimal::Decimal = close.parse().unwrap();
    MarketEvent::Candle(Candle {
        symbol: btc(),
        interval: Interval::M1,
        open_time_ms: open_ms,
        close_time_ms: open_ms + 59_999,
        open: c,
        high: c,
        low: c,
        close: c,
        volume: dec!(1),
        quote_volume: c,
        trades: 2,
        closed,
    })
}

#[tokio::test]
async fn candles_and_trades_at_requested_interval() {
    let (_fake, tx, h) = start(vec![], Interval::M5).await;
    let mut candles = h.subscribe_candles();
    let mut trades = h.subscribe_trades();
    let t0: TsMs = 1_699_999_800_000; // aligned to 5m
    tx.send(Ok(one_minute(t0, "1", false))).await.unwrap();
    for i in 0..5 {
        tx.send(Ok(one_minute(t0 + i * 60_000, &format!("{}", i + 1), true)))
            .await
            .unwrap();
    }
    let trade = parse_stream_message(include_str!("fixtures/trade.json"))
        .unwrap()
        .unwrap();
    tx.send(Ok(trade)).await.unwrap();

    let c = tokio::time::timeout(WAIT, candles.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c.interval, Interval::M5);
    assert_eq!(c.open_time_ms, t0);
    assert_eq!(c.close_time_ms, t0 + 300_000 - 1);
    assert_eq!(c.open, dec!(1));
    assert_eq!(c.high, dec!(5));
    assert_eq!(c.low, dec!(1));
    assert_eq!(c.close, dec!(5));
    assert_eq!(c.volume, dec!(5));
    assert_eq!(c.trades, 10);
    assert!(c.closed);

    let t: Trade = tokio::time::timeout(WAIT, trades.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(t.trade_id, 3245123);
    assert!(candles.try_recv().is_err(), "exactly one 5m candle");
    h.shutdown().await;
}

#[tokio::test]
async fn stream_end_clears_tob() {
    let (_fake, tx, h) = start(vec![Ok(snapshot(1000, "100", "101"))], Interval::M1).await;
    tx.send(Ok(diff(1001, 1002, 1))).await.unwrap();
    wait_tob(&h, Option::is_some).await;
    drop(tx);
    wait_tob(&h, Option::is_none).await;
    h.shutdown().await;
}
