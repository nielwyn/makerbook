//! tonic service: maps every RPC in proto/engine.proto onto the [`Engine`].

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{Stream, StreamExt};
use makerbook_domain::{Candle, EngineEvent, TopOfBook, Trade};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Response, Status};

use crate::convert;
use crate::pb;
use crate::runtime::{Engine, StreamGuard};

/// Status every open server stream ends with on engine shutdown.
fn shutting_down() -> Status {
    Status::unavailable("engine shutting down")
}

type Closed = Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>;

/// TopOfBook updates are sent at most this often per stream (≤ 10/s).
const TOB_MIN_GAP: Duration = Duration::from_millis(100);
/// Buffer between a StreamMarket forwarder and the client.
const MARKET_CHANNEL: usize = 1024;

type BoxStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send + 'static>>;

/// gRPC front end of the engine.
#[derive(Clone)]
pub struct EngineGrpc {
    engine: Arc<Engine>,
}

impl EngineGrpc {
    /// Wraps an engine.
    pub fn new(engine: Arc<Engine>) -> Self {
        Self { engine }
    }
}

/// Replay first, then live events. A lagging subscriber gets ABORTED "lagged" and the stream
/// ends; the client resumes from its last seq. On shutdown (`closed`) the events already
/// published are still delivered, then the stream ends with UNAVAILABLE.
fn event_stream(
    run_id: String,
    replay: Vec<EngineEvent>,
    rx: broadcast::Receiver<EngineEvent>,
    closed: Closed,
    guard: StreamGuard,
) -> BoxStream<pb::EngineEvent> {
    let rid = run_id.clone();
    let replay = futures_util::stream::iter(
        replay
            .into_iter()
            .map(move |e| Ok(convert::event_to_pb(&rid, &e))),
    );
    let live = futures_util::stream::unfold(Some((rx, closed, guard)), move |state| {
        let run_id = run_id.clone();
        async move {
            let (mut rx, mut closed, guard) = state?;
            tokio::select! {
                biased;
                r = rx.recv() => match r {
                    Ok(e) => Some((Ok(convert::event_to_pb(&run_id, &e)), Some((rx, closed, guard)))),
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!(skipped = n, "event subscriber lagged; ending stream");
                        Some((Err(Status::aborted("lagged")), None))
                    }
                    Err(RecvError::Closed) => None,
                },
                () = &mut closed => Some((Err(shutting_down()), None)),
            }
        }
    });
    Box::pin(replay.chain(live))
}

fn market_update(u: pb::market_update::Update) -> Result<pb::MarketUpdate, Status> {
    Ok(pb::MarketUpdate { update: Some(u) })
}

/// Market receivers of one StreamMarket.
struct MarketRx {
    tob: watch::Receiver<Option<TopOfBook>>,
    trades: broadcast::Receiver<Trade>,
    candles: broadcast::Receiver<Candle>,
}

/// gRPC metadata key of a StreamMarket request asking for a deeper 1m backfill (unix ms).
const BACKFILL_FROM_HEADER: &str = "x-backfill-from-ms";

/// One StreamMarket: the backfill (closed candles, oldest first; a failed fetch sends none),
/// then live updates. Ends with UNAVAILABLE on shutdown.
async fn run_market_stream(
    engine: Arc<Engine>,
    symbol: makerbook_domain::Symbol,
    interval: makerbook_domain::Interval,
    from_ms: Option<i64>,
    rx: MarketRx,
    tx: mpsc::Sender<Result<pb::MarketUpdate, Status>>,
    _guard: StreamGuard,
) {
    use pb::market_update::Update;
    let mut closed: Closed = Box::pin(engine.closed());
    let backfill = tokio::select! {
        b = async {
            match from_ms {
                Some(f) => engine.backfill_since(&symbol, interval, f).await,
                None => engine.backfill(&symbol, interval).await,
            }
        } => b,
        () = &mut closed => {
            let _ = tx.send(Err(shutting_down())).await;
            return;
        }
        _ = tx.closed() => return,
    };
    drop(engine);
    let n = backfill.len();
    for c in backfill {
        if tx
            .send(market_update(Update::Candle(convert::candle_to_pb(&c))))
            .await
            .is_err()
        {
            return;
        }
    }
    if n > 0 {
        tracing::debug!(%symbol, interval = interval.as_str(), candles = n, "candle backfill sent");
    }
    forward_market(rx, tx, closed).await;
}

/// Forwards one market to a client until it disconnects. TopOfBook is throttled (latest wins).
async fn forward_market(
    rx: MarketRx,
    tx: mpsc::Sender<Result<pb::MarketUpdate, Status>>,
    mut closed: Closed,
) {
    use pb::market_update::Update;
    let MarketRx {
        mut tob,
        mut trades,
        mut candles,
    } = rx;
    let mut next_tob = tokio::time::Instant::now();
    let mut tob_pending = tob.borrow().is_some();
    let (mut tob_open, mut trades_open, mut candles_open) = (true, true, true);
    loop {
        tokio::select! {
            _ = tx.closed() => return,
            () = &mut closed => {
                let _ = tx.send(Err(shutting_down())).await;
                return;
            }
            r = tob.changed(), if tob_open && !tob_pending => match r {
                Ok(()) => tob_pending = true,
                Err(_) => tob_open = false,
            },
            _ = tokio::time::sleep_until(next_tob), if tob_pending => {
                tob_pending = false;
                next_tob = tokio::time::Instant::now() + TOB_MIN_GAP;
                let latest = tob.borrow_and_update().clone();
                if let Some(t) = latest {
                    if tx.send(market_update(Update::TopOfBook(convert::tob_to_pb(&t)))).await.is_err() {
                        return;
                    }
                }
            }
            r = trades.recv(), if trades_open => match r {
                Ok(t) => {
                    if tx.send(market_update(Update::Trade(convert::trade_to_pb(&t)))).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(n)) => tracing::warn!(skipped = n, "market stream lagged on trades"),
                Err(RecvError::Closed) => trades_open = false,
            },
            r = candles.recv(), if candles_open => match r {
                Ok(c) => {
                    if tx.send(market_update(Update::Candle(convert::candle_to_pb(&c)))).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(n)) => tracing::warn!(skipped = n, "market stream lagged on candles"),
                Err(RecvError::Closed) => candles_open = false,
            },
        }
        if !tob_open && !trades_open && !candles_open && !tob_pending {
            let _ = tx.send(Err(Status::unavailable("market feed ended"))).await;
            return;
        }
    }
}

#[tonic::async_trait]
impl pb::engine_service_server::EngineService for EngineGrpc {
    type StreamMarketStream = BoxStream<pb::MarketUpdate>;
    type StreamEventsStream = BoxStream<pb::EngineEvent>;
    type RunBacktestStream = BoxStream<pb::BacktestUpdate>;

    async fn stream_market(
        &self,
        request: Request<pb::StreamMarketRequest>,
    ) -> Result<Response<Self::StreamMarketStream>, Status> {
        // Optional metadata `x-backfill-from-ms`: backfill 1m candles from that time (see
        // `Engine::backfill_since`). Not part of the proto; a bad value is ignored.
        let from_ms = request
            .metadata()
            .get(BACKFILL_FROM_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<i64>().ok());
        let req = request.into_inner();
        let symbol = convert::symbol_from_pb("symbol", &req.symbol)?;
        let interval = convert::interval_from_pb(req.interval)?;
        if self.engine.is_closing() {
            return Err(shutting_down());
        }
        // Subscribe before the backfill fetch so no live update is missed.
        let (tob, trades, candles) = self.engine.market_streams(&symbol, interval).await?;
        let guard = self.engine.market_stream_guard();
        let (tx, rx) = mpsc::channel(MARKET_CHANNEL);
        tokio::spawn(run_market_stream(
            Arc::clone(&self.engine),
            symbol,
            interval,
            from_ms,
            MarketRx {
                tob,
                trades,
                candles,
            },
            tx,
            guard,
        ));
        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    async fn stream_events(
        &self,
        request: Request<pb::StreamEventsRequest>,
    ) -> Result<Response<Self::StreamEventsStream>, Status> {
        let req = request.into_inner();
        if self.engine.is_closing() {
            return Err(shutting_down());
        }
        let (replay, rx) = self
            .engine
            .bus
            .subscribe_from(&req.engine_run_id, req.after_seq)?;
        let run_id = self.engine.bus.run_id().to_string();
        Ok(Response::new(event_stream(
            run_id,
            replay,
            rx,
            Box::pin(self.engine.closed()),
            self.engine.event_stream_guard(),
        )))
    }

    async fn start_strategy(
        &self,
        request: Request<pb::StartStrategyRequest>,
    ) -> Result<Response<pb::StartStrategyResponse>, Status> {
        let state = self.engine.start_strategy(request.into_inner()).await?;
        Ok(Response::new(pb::StartStrategyResponse {
            state: convert::strategy_state_to_pb(state).into(),
        }))
    }

    async fn stop_strategy(
        &self,
        request: Request<pb::StopStrategyRequest>,
    ) -> Result<Response<pb::StopStrategyResponse>, Status> {
        let req = request.into_inner();
        let id = convert::strategy_id_from_pb("strategy_id", &req.strategy_id)?;
        let (state, canceled) = self
            .engine
            .stop_strategy(id, req.cancel_open_orders)
            .await?;
        Ok(Response::new(pb::StopStrategyResponse {
            state: convert::strategy_state_to_pb(state).into(),
            canceled_orders: canceled,
        }))
    }

    async fn run_backtest(
        &self,
        request: Request<pb::RunBacktestRequest>,
    ) -> Result<Response<Self::RunBacktestStream>, Status> {
        let rx = crate::backtest_svc::start(&self.engine, request.into_inner()).await?;
        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }

    async fn halt(
        &self,
        request: Request<pb::HaltRequest>,
    ) -> Result<Response<pb::HaltResponse>, Status> {
        let reason = request.into_inner().reason;
        let (canceled_orders, stopped_strategies) = self.engine.halt(&reason).await;
        Ok(Response::new(pb::HaltResponse {
            canceled_orders,
            stopped_strategies,
        }))
    }

    async fn resume(
        &self,
        request: Request<pb::ResumeRequest>,
    ) -> Result<Response<pb::ResumeResponse>, Status> {
        self.engine.resume(&request.into_inner().reason).await;
        Ok(Response::new(pb::ResumeResponse {}))
    }

    async fn get_status(
        &self,
        _request: Request<pb::GetStatusRequest>,
    ) -> Result<Response<pb::GetStatusResponse>, Status> {
        Ok(Response::new(self.engine.status()))
    }

    async fn set_exchange_credentials(
        &self,
        request: Request<pb::SetExchangeCredentialsRequest>,
    ) -> Result<Response<pb::SetExchangeCredentialsResponse>, Status> {
        self.engine.set_credentials(request.get_ref()).await?;
        // C4 §4: watch orders left by an earlier run without waiting for a live strategy.
        let engine = Arc::clone(&self.engine);
        tokio::spawn(async move {
            if let Err(e) = engine.warm_live().await {
                tracing::warn!(
                    error = e.message(),
                    "live warm-up failed; retried on next live start"
                );
            }
        });
        Ok(Response::new(pb::SetExchangeCredentialsResponse {}))
    }
}
