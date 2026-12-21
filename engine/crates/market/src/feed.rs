//! MarketFeed: one market-data stream → synced book, top-of-book, trades and closed candles.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use makerbook_domain::{
    BookLevel, Candle, ExchangeError, Interval, MarketData, MarketEvent, MarketStream, StreamKind,
    Symbol, TopOfBook, Trade, TsMs,
};
use tokio::sync::{broadcast, oneshot, watch};
use tokio::task::JoinHandle;

use crate::{Backoff, BookSync, CandleAggregator, MarketError, SyncAction};

const SNAPSHOT_LIMIT: u16 = 1000;
const TRADES_CAPACITY: usize = 4096;
const CANDLES_CAPACITY: usize = 256;

fn lock(m: &Mutex<BookSync>) -> MutexGuard<'_, BookSync> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts market feeds.
pub struct MarketFeed;

impl MarketFeed {
    /// Subscribes to trades, depth and 1m candles for `symbol` and starts a background task
    /// that keeps the local book synced and aggregates closed candles to `interval`.
    pub async fn start(
        md: Arc<dyn MarketData>,
        symbol: Symbol,
        interval: Interval,
    ) -> Result<MarketFeedHandle, MarketError> {
        let stream = md
            .subscribe(
                &symbol,
                &[
                    StreamKind::Trades,
                    StreamKind::Depth,
                    StreamKind::Candles(Interval::M1),
                ],
            )
            .await?;
        let (tob_tx, tob_rx) = watch::channel(None);
        let (trades_tx, _) = broadcast::channel(TRADES_CAPACITY);
        let (candles_tx, _) = broadcast::channel(CANDLES_CAPACITY);
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let (resync_tx, resync_rx) = watch::channel(0);
        let sync = Arc::new(Mutex::new(BookSync::new(symbol.clone())));
        let worker = Worker {
            md,
            symbol: symbol.clone(),
            aggregator: CandleAggregator::new(symbol, interval),
            sync: Arc::clone(&sync),
            tob_tx,
            trades_tx: trades_tx.clone(),
            candles_tx: candles_tx.clone(),
            resync_tx,
            last_depth_ts: 0,
        };
        let task = tokio::spawn(worker.run(stream, shutdown_rx));
        Ok(MarketFeedHandle {
            tob_rx,
            trades_tx,
            candles_tx,
            resync_rx,
            sync,
            shutdown_tx,
            task,
        })
    }
}

/// Handle to a running feed. Dropping it also stops the feed.
pub struct MarketFeedHandle {
    tob_rx: watch::Receiver<Option<TopOfBook>>,
    trades_tx: broadcast::Sender<Trade>,
    candles_tx: broadcast::Sender<Candle>,
    resync_rx: watch::Receiver<u64>,
    sync: Arc<Mutex<BookSync>>,
    shutdown_tx: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl MarketFeedHandle {
    /// Latest top of book; None while the book is unsynced.
    pub fn top_of_book(&self) -> watch::Receiver<Option<TopOfBook>> {
        self.tob_rx.clone()
    }

    /// Closed candles at the feed's interval.
    pub fn subscribe_candles(&self) -> broadcast::Receiver<Candle> {
        self.candles_tx.subscribe()
    }

    /// Counts stream outages and book resyncs: bumped on every `Disconnected` from the market
    /// stream and every time the book (re)syncs from a snapshot. Candles may be missing or
    /// partial around a bump (e.g. after the host was suspended), so consumers re-check them.
    pub fn resyncs(&self) -> watch::Receiver<u64> {
        self.resync_rx.clone()
    }

    /// Public trades.
    pub fn subscribe_trades(&self) -> broadcast::Receiver<Trade> {
        self.trades_tx.subscribe()
    }

    /// Up to `levels` levels per side, best first; empty while unsynced.
    pub fn depth(&self, levels: usize) -> (Vec<BookLevel>, Vec<BookLevel>) {
        lock(&self.sync)
            .book()
            .map(|b| b.depth(levels))
            .unwrap_or_default()
    }

    /// Stops the feed and waits for its task to finish.
    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(());
        if let Err(e) = self.task.await {
            tracing::warn!(error = %e, "market feed task failed");
        }
    }
}

struct Worker {
    md: Arc<dyn MarketData>,
    symbol: Symbol,
    aggregator: CandleAggregator,
    sync: Arc<Mutex<BookSync>>,
    tob_tx: watch::Sender<Option<TopOfBook>>,
    trades_tx: broadcast::Sender<Trade>,
    candles_tx: broadcast::Sender<Candle>,
    resync_tx: watch::Sender<u64>,
    last_depth_ts: TsMs,
}

/// The feed was asked to stop.
struct Stop;

impl Worker {
    async fn run(mut self, mut stream: MarketStream, mut shutdown: oneshot::Receiver<()>) {
        loop {
            let item = tokio::select! {
                _ = &mut shutdown => break,
                item = stream.next() => item,
            };
            let Some(item) = item else {
                tracing::info!(symbol = %self.symbol, "market stream ended");
                break;
            };
            if let Err(Stop) = self.handle(item, &mut shutdown).await {
                break;
            }
        }
        self.tob_tx.send_replace(None);
    }

    async fn handle(
        &mut self,
        item: Result<MarketEvent, ExchangeError>,
        shutdown: &mut oneshot::Receiver<()>,
    ) -> Result<(), Stop> {
        match item {
            Ok(MarketEvent::Trade(t)) if t.symbol == self.symbol => {
                let _ = self.trades_tx.send(t);
            }
            Ok(MarketEvent::Candle(c)) => {
                if let Some(out) = self.aggregator.push(&c) {
                    let _ = self.candles_tx.send(out);
                }
            }
            Ok(MarketEvent::Depth(d)) if d.symbol == self.symbol => {
                self.last_depth_ts = d.ts_ms;
                let action = lock(&self.sync).on_diff(d);
                if action == SyncAction::FetchSnapshot {
                    self.publish_tob();
                    self.fetch_snapshot(shutdown).await?;
                }
                self.publish_tob();
            }
            Ok(_) => {}
            Err(ExchangeError::Disconnected) => {
                tracing::warn!(symbol = %self.symbol, "market stream disconnected; resyncing book");
                lock(&self.sync).on_disconnect();
                self.bump_resync();
                self.publish_tob();
            }
            Err(e) => tracing::warn!(symbol = %self.symbol, error = %e, "market stream error"),
        }
        Ok(())
    }

    /// Fetches snapshots until the book syncs (stale or failed fetches retry with backoff).
    async fn fetch_snapshot(&mut self, shutdown: &mut oneshot::Receiver<()>) -> Result<(), Stop> {
        let mut backoff = Backoff::new(250, 30_000);
        loop {
            let res = tokio::select! {
                _ = &mut *shutdown => return Err(Stop),
                r = self.md.depth_snapshot(&self.symbol, SNAPSHOT_LIMIT) => r,
            };
            match res {
                Ok(snap) => {
                    let id = snap.last_update_id;
                    if lock(&self.sync).on_snapshot(snap) == SyncAction::None {
                        tracing::info!(symbol = %self.symbol, last_update_id = id, "book synced");
                        self.bump_resync();
                        return Ok(());
                    }
                    tracing::debug!(symbol = %self.symbol, last_update_id = id, "snapshot did not bridge; refetching");
                }
                Err(e) => {
                    tracing::warn!(symbol = %self.symbol, error = %e, "depth snapshot failed")
                }
            }
            let delay = Duration::from_millis(backoff.next_delay_ms());
            tokio::select! {
                _ = &mut *shutdown => return Err(Stop),
                _ = tokio::time::sleep(delay) => {}
            }
        }
    }

    fn bump_resync(&self) {
        self.resync_tx.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn publish_tob(&self) {
        let tob = lock(&self.sync)
            .book()
            .and_then(|b| b.top_of_book(self.last_depth_ts));
        self.tob_tx.send_if_modified(|cur| {
            if *cur == tob {
                false
            } else {
                *cur = tob;
                true
            }
        });
    }
}
