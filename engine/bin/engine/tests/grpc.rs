//! End-to-end gRPC tests: in-process server on 127.0.0.1:0, tonic client, scripted market data.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use makerbook_domain::{
    Balance, BookLevel, BookSnapshot, Candle, ClientOrderId, DepthUpdate, Exchange, ExchangeError,
    FeeSchedule, Fill, Interval, Liquidity, MarketData, MarketEvent, MarketStream, Mode, Order,
    OrderRequest, OrderStatus, StreamKind, Symbol, SymbolRules, Trade, TsMs,
};
use makerbook_engine::pb::engine_event::Event;
use makerbook_engine::pb::engine_service_client::EngineServiceClient;
use makerbook_engine::{pb, Engine, EngineConfig, ExchangeFactory, LiveExchange};
use makerbook_exec::ManualClock;
use makerbook_market::{
    ApiRestrictions, KeyPermissionSource, SymbolFilterSource, TestnetCredentials, UserDataSource,
    UserStream, UserStreamEvent, Venue,
};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tokio_stream::StreamExt;
use tonic::transport::Channel;
use tonic::{Code, Streaming};

const T0: TsMs = 1_704_067_200_000; // 2024-01-01T00:00:00Z
const MIN: i64 = 60_000;
const WAIT: Duration = Duration::from_secs(10);

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").unwrap()
}

type Tx = mpsc::UnboundedSender<Result<MarketEvent, ExchangeError>>;

/// Scripted market data: the test pushes depth diffs, trades and 1m candles.
#[derive(Default)]
struct FakeMarketData {
    subs: Mutex<Vec<Tx>>,
    next_update_id: AtomicU64,
    last_tob: Mutex<Option<(Decimal, Decimal)>>,
    klines: Mutex<Vec<Candle>>,
    /// Makes every klines request fail.
    klines_fail: AtomicBool,
    /// Event time of the depth diffs `set_tob` sends (0 = T0).
    depth_ts: AtomicI64,
}

impl FakeMarketData {
    fn send(&self, ev: MarketEvent) {
        for tx in self.subs.lock().unwrap().iter() {
            let _ = tx.send(Ok(ev.clone()));
        }
    }

    fn set_tob(&self, bid: Decimal, ask: Decimal) {
        let id = self.next_update_id.fetch_add(1, Ordering::SeqCst) + 1;
        let mut bids = vec![BookLevel {
            price: bid,
            qty: dec!(1),
        }];
        let mut asks = vec![BookLevel {
            price: ask,
            qty: dec!(1),
        }];
        if let Some((b, a)) = self.last_tob.lock().unwrap().replace((bid, ask)) {
            if b != bid {
                bids.push(BookLevel {
                    price: b,
                    qty: dec!(0),
                });
            }
            if a != ask {
                asks.push(BookLevel {
                    price: a,
                    qty: dec!(0),
                });
            }
        }
        self.send(MarketEvent::Depth(DepthUpdate {
            symbol: btc(),
            first_update_id: id,
            final_update_id: id,
            bids,
            asks,
            ts_ms: match self.depth_ts.load(Ordering::SeqCst) {
                0 => T0,
                ts => ts,
            },
        }));
    }

    /// The market stream reconnected after an outage (e.g. the host was suspended).
    fn disconnect(&self) {
        for tx in self.subs.lock().unwrap().iter() {
            let _ = tx.send(Err(ExchangeError::Disconnected));
        }
    }

    fn candle(&self, i: i64, close: Decimal) {
        self.send(MarketEvent::Candle(candle_1m(i, close)));
    }

    fn trade(&self, id: u64, price: Decimal) {
        self.send(MarketEvent::Trade(Trade {
            symbol: btc(),
            trade_id: id,
            price,
            qty: dec!(0.5),
            ts_ms: T0,
            buyer_is_maker: true,
        }));
    }
}

fn candle_1m(i: i64, close: Decimal) -> Candle {
    Candle {
        symbol: btc(),
        interval: Interval::M1,
        open_time_ms: T0 + i * MIN,
        close_time_ms: T0 + i * MIN + MIN - 1,
        open: close,
        high: close,
        low: close,
        close,
        volume: dec!(1),
        quote_volume: close,
        trades: 1,
        closed: true,
    }
}

#[async_trait::async_trait]
impl MarketData for FakeMarketData {
    fn exchange(&self) -> &'static str {
        "binance"
    }

    async fn subscribe(
        &self,
        _symbol: &Symbol,
        _streams: &[StreamKind],
    ) -> Result<MarketStream, ExchangeError> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.subs.lock().unwrap().push(tx);
        Ok(Box::pin(UnboundedReceiverStream::new(rx)))
    }

    async fn depth_snapshot(
        &self,
        symbol: &Symbol,
        _limit: u16,
    ) -> Result<BookSnapshot, ExchangeError> {
        // Bridges the newest diff sent, so the book also resyncs after a disconnect.
        let id = self.next_update_id.load(Ordering::SeqCst).saturating_sub(1);
        Ok(BookSnapshot {
            symbol: symbol.clone(),
            last_update_id: id,
            bids: vec![],
            asks: vec![],
        })
    }

    async fn klines(
        &self,
        _symbol: &Symbol,
        interval: Interval,
        start_ms: TsMs,
        end_ms: TsMs,
        limit: u16,
    ) -> Result<Vec<Candle>, ExchangeError> {
        if self.klines_fail.load(Ordering::SeqCst) {
            return Err(ExchangeError::Network("klines down".into()));
        }
        Ok(self
            .klines
            .lock()
            .unwrap()
            .iter()
            .filter(|c| {
                c.interval == interval && c.open_time_ms >= start_ms && c.open_time_ms < end_ms
            })
            .take(usize::from(limit))
            .cloned()
            .collect())
    }

    async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError> {
        Ok(SymbolRules::new(
            symbol.clone(),
            dec!(0.01),
            dec!(0.00001),
            dec!(0.00001),
            dec!(5),
        )
        .unwrap())
    }
}

struct Harness {
    md: Arc<FakeMarketData>,
    clock: Arc<ManualClock>,
    engine: Arc<Engine>,
    client: EngineServiceClient<Channel>,
    _stop: oneshot::Sender<()>,
    _dir: tempfile::TempDir,
}

async fn harness(live_enabled: bool) -> Harness {
    harness_with(live_enabled, None).await
}

async fn harness_with(live_enabled: bool, factory: Option<ExchangeFactory>) -> Harness {
    harness_backfill(live_enabled, factory, 0).await
}

async fn harness_backfill(
    live_enabled: bool,
    factory: Option<ExchangeFactory>,
    backfill_candles: u16,
) -> Harness {
    harness_venue(live_enabled, factory, backfill_candles, Venue::Testnet).await
}

async fn harness_venue(
    live_enabled: bool,
    factory: Option<ExchangeFactory>,
    backfill_candles: u16,
    venue: Venue,
) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = EngineConfig {
        listen: addr,
        live_enabled,
        fees: FeeSchedule {
            maker_bps: dec!(10),
            taker_bps: dec!(10),
        },
        data_dir: dir.path().to_path_buf(),
        event_buffer: 10_000,
        backfill_candles,
        max_tob_age_ms: makerbook_engine::config::DEFAULT_MAX_TOB_AGE_MS,
        order_ttl_candles: makerbook_engine::config::DEFAULT_ORDER_TTL_CANDLES,
        venue,
        mainnet_max_at_risk_quote: makerbook_engine::mainnet::MAINNET_MAX_AT_RISK_QUOTE,
    };
    let md = Arc::new(FakeMarketData::default());
    let clock = Arc::new(ManualClock::new(T0));
    let engine = match factory {
        Some(f) => Engine::new_with(config, md.clone(), clock.clone(), f),
        None => Engine::new(config, md.clone(), clock.clone()),
    };
    let (stop, stop_rx) = oneshot::channel::<()>();
    tokio::spawn(makerbook_engine::serve_with_listener(
        Arc::clone(&engine),
        listener,
        async move {
            let _ = stop_rx.await;
        },
    ));
    let client = EngineServiceClient::connect(format!("http://{addr}"))
        .await
        .unwrap();
    Harness {
        md,
        clock,
        engine,
        client,
        _stop: stop,
        _dir: dir,
    }
}

fn risk_limits() -> pb::RiskLimits {
    pb::RiskLimits {
        max_order_quote: "200".into(),
        max_position_quote: "100000".into(),
        max_daily_loss_quote: "500".into(),
        max_drawdown_pct: "50".into(),
        max_open_orders: 3,
    }
}

const DCA_PARAMS: &str =
    r#"{"quote_amount":"100","every_n_candles":1,"max_buys":null,"limit_offset_bps":"10"}"#;

fn sid(n: u32) -> String {
    format!("0190a1b2-c3d4-7e5f-8a9b-{n:012x}")
}

fn start_req(id: &str, mode: pb::Mode) -> pb::StartStrategyRequest {
    pb::StartStrategyRequest {
        strategy_id: id.into(),
        kind: pb::StrategyKind::Dca.into(),
        symbol: "BTCUSDT".into(),
        interval: pb::Interval::Interval1m.into(),
        mode: mode.into(),
        params_json: DCA_PARAMS.into(),
        risk_limits: Some(risk_limits()),
        initial_quote_balance: "1000".into(),
        initial_position: None,
        owned_client_order_ids: vec![],
        day_start_equity: None,
        peak_equity: None,
    }
}

fn kind(e: &pb::EngineEvent) -> &'static str {
    match &e.event {
        Some(Event::OrderUpdate(_)) => "order_update",
        Some(Event::Fill(_)) => "fill",
        Some(Event::Position(_)) => "position",
        Some(Event::StrategyStatus(_)) => "strategy_status",
        Some(Event::Signal(_)) => "signal",
        Some(Event::RiskRejected(_)) => "risk_rejected",
        Some(Event::Halted(_)) => "halted",
        Some(Event::Resumed(_)) => "resumed",
        None => "none",
    }
}

fn order_status(e: &pb::EngineEvent) -> Option<pb::OrderStatus> {
    match &e.event {
        Some(Event::OrderUpdate(o)) => pb::OrderStatus::try_from(o.status).ok(),
        _ => None,
    }
}

fn strategy_state(e: &pb::EngineEvent) -> Option<pb::StrategyState> {
    match &e.event {
        Some(Event::StrategyStatus(s)) => pb::StrategyState::try_from(s.state).ok(),
        _ => None,
    }
}

async fn events(
    client: &mut EngineServiceClient<Channel>,
    run: &str,
    after: u64,
) -> Streaming<pb::EngineEvent> {
    client
        .stream_events(pb::StreamEventsRequest {
            engine_run_id: run.into(),
            after_seq: after,
        })
        .await
        .unwrap()
        .into_inner()
}

/// Reads events until `done` returns true for one; returns all read.
async fn read_until(
    s: &mut Streaming<pb::EngineEvent>,
    mut done: impl FnMut(&pb::EngineEvent) -> bool,
) -> Vec<pb::EngineEvent> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let e = tokio::time::timeout_at(deadline, s.next())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "timed out; got {:?}",
                    out.iter().map(kind).collect::<Vec<_>>()
                )
            })
            .expect("stream ended")
            .expect("stream error");
        let stop = done(&e);
        out.push(e);
        if stop {
            return out;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dca_paper_flow_events_status_and_resume() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let id = sid(1);
    let resp = h
        .client
        .start_strategy(start_req(&id, pb::Mode::Paper))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(resp.state, pb::StrategyState::Running as i32);

    // Twice → ALREADY_EXISTS.
    let err = h
        .client
        .start_strategy(start_req(&id, pb::Mode::Paper))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::AlreadyExists);

    h.md.set_tob(dec!(50000), dec!(50001));
    h.md.candle(0, dec!(50000));
    let mut got = read_until(&mut ev, |e| order_status(e) == Some(pb::OrderStatus::New)).await;
    // Limit = 50000 * (1 - 10/10000) = 49950; a trade through it fills the maker order.
    h.md.trade(1, dec!(49900));
    got.extend(read_until(&mut ev, |e| kind(e) == "position").await);

    let kinds: Vec<&str> = got.iter().map(kind).collect();
    assert_eq!(
        kinds,
        vec![
            "strategy_status",
            "strategy_status",
            "signal",
            "order_update",
            "fill",
            "order_update",
            "position"
        ]
    );
    assert_eq!(strategy_state(&got[0]), Some(pb::StrategyState::Starting));
    assert_eq!(strategy_state(&got[1]), Some(pb::StrategyState::Running));
    assert_eq!(order_status(&got[5]), Some(pb::OrderStatus::Filled));
    let seqs: Vec<u64> = got.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=7).collect::<Vec<_>>());
    let run_id = got[0].engine_run_id.clone();
    assert!(got.iter().all(|e| e.engine_run_id == run_id));
    match &got[4].event {
        Some(Event::Fill(f)) => {
            assert_eq!(f.price.parse::<Decimal>().unwrap(), dec!(49950));
            assert_eq!(f.qty.parse::<Decimal>().unwrap(), dec!(0.002));
            assert_eq!(f.liquidity, pb::Liquidity::Maker as i32);
        }
        other => panic!("expected fill, got {other:?}"),
    }
    // Paper charges the buy fee in the base asset (like live Binance spot): net qty.
    let base_fee = match &got[4].event {
        Some(Event::Fill(f)) => {
            assert_eq!(f.fee_asset, "BTC");
            f.fee.parse::<Decimal>().unwrap()
        }
        _ => unreachable!(),
    };
    match &got[6].event {
        Some(Event::Position(p)) => {
            assert_eq!(p.qty.parse::<Decimal>().unwrap(), dec!(0.002) - base_fee)
        }
        other => panic!("expected position, got {other:?}"),
    }

    // GetStatus lists the running strategy and its position.
    let st = h
        .client
        .get_status(pb::GetStatusRequest {})
        .await
        .unwrap()
        .into_inner();
    assert_eq!(st.engine_run_id, run_id);
    assert_eq!(st.last_seq, 7);
    assert!(!st.halted && !st.live_enabled);
    assert_eq!(st.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(st.started_ms, T0);
    assert_eq!(st.strategies.len(), 1);
    let s = &st.strategies[0];
    assert_eq!(s.strategy_id, id);
    assert_eq!(s.state, pb::StrategyState::Running as i32);
    assert_eq!(s.kind, pb::StrategyKind::Dca as i32);
    assert_eq!(s.mode, pb::Mode::Paper as i32);
    let pos = s.position.as_ref().unwrap();
    assert_eq!(pos.qty.parse::<Decimal>().unwrap(), dec!(0.002) - base_fee);
    assert!(s.open_orders.is_empty());

    // Resume from seq 3 replays 4..=7.
    let mut resumed = events(&mut h.client, &run_id, 3).await;
    let replay = read_until(&mut resumed, |e| e.seq == 7).await;
    assert_eq!(
        replay.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![4, 5, 6, 7]
    );
    // Unknown run → FAILED_PRECONDITION.
    let err = h
        .client
        .stream_events(pb::StreamEventsRequest {
            engine_run_id: "other".into(),
            after_seq: 1,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::FailedPrecondition);

    // StopStrategy → stopping, stopped.
    let stop = h
        .client
        .stop_strategy(pb::StopStrategyRequest {
            strategy_id: id.clone(),
            cancel_open_orders: true,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(stop.state, pb::StrategyState::Stopped as i32);
    let tail = read_until(&mut ev, |e| {
        strategy_state(e) == Some(pb::StrategyState::Stopped)
    })
    .await;
    assert_eq!(strategy_state(&tail[0]), Some(pb::StrategyState::Stopping));
    // An owner stop carries no message (the API never auto-resumes it).
    for e in &tail {
        if let Some(Event::StrategyStatus(st)) = &e.event {
            assert_eq!(st.message, None);
        }
    }
    // Unknown strategy → NOT_FOUND.
    let err = h
        .client
        .stop_strategy(pb::StopStrategyRequest {
            strategy_id: sid(999),
            cancel_open_orders: false,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::NotFound);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_strategy_validation_and_live_gate() {
    let mut h = harness(false).await;
    let err = h
        .client
        .start_strategy(start_req(&sid(1), pb::Mode::Live))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::FailedPrecondition);
    let err = h
        .client
        .start_strategy(start_req(&sid(1), pb::Mode::Backtest))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::InvalidArgument);
    let mut bad = start_req(&sid(1), pb::Mode::Paper);
    bad.kind = 0;
    assert_eq!(
        h.client.start_strategy(bad).await.unwrap_err().code(),
        Code::InvalidArgument
    );
    let mut bad = start_req(&sid(1), pb::Mode::Paper);
    bad.params_json = "{\"nope\":1}".into();
    assert_eq!(
        h.client.start_strategy(bad).await.unwrap_err().code(),
        Code::InvalidArgument
    );
    let mut bad = start_req(&sid(1), pb::Mode::Paper);
    bad.initial_quote_balance = "1,000".into();
    assert_eq!(
        h.client.start_strategy(bad).await.unwrap_err().code(),
        Code::InvalidArgument
    );
    let mut bad = start_req(&sid(1), pb::Mode::Paper);
    bad.risk_limits.as_mut().unwrap().max_drawdown_pct = "0".into();
    assert_eq!(
        h.client.start_strategy(bad).await.unwrap_err().code(),
        Code::InvalidArgument
    );

    // Gate on but no credentials → FAILED_PRECONDITION.
    let mut h = harness(true).await;
    let err = h
        .client
        .start_strategy(start_req(&sid(2), pb::Mode::Live))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::FailedPrecondition);
    assert!(
        err.message().contains("no testnet credentials"),
        "{}",
        err.message()
    );
    let st = h
        .client
        .get_status(pb::GetStatusRequest {})
        .await
        .unwrap()
        .into_inner();
    assert!(st.live_enabled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn halt_with_50_open_orders_under_one_second_then_resume() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    for n in 0..50 {
        h.client
            .start_strategy(start_req(&sid(n), pb::Mode::Paper))
            .await
            .unwrap();
    }
    h.md.set_tob(dec!(50000), dec!(50001));
    h.md.candle(0, dec!(50000));
    let mut new_orders = 0;
    read_until(&mut ev, |e| {
        if order_status(e) == Some(pb::OrderStatus::New) {
            new_orders += 1;
        }
        new_orders == 50
    })
    .await;
    let st = h
        .client
        .get_status(pb::GetStatusRequest {})
        .await
        .unwrap()
        .into_inner();
    let open: usize = st.strategies.iter().map(|s| s.open_orders.len()).sum();
    assert_eq!(open, 50);

    let t = Instant::now();
    let resp = h
        .client
        .halt(pb::HaltRequest {
            reason: "test".into(),
        })
        .await
        .unwrap()
        .into_inner();
    let elapsed = t.elapsed();
    assert!(elapsed < Duration::from_secs(1), "halt took {elapsed:?}");
    assert_eq!(resp.canceled_orders, 50);
    assert_eq!(resp.stopped_strategies, 50);

    let (mut canceled, mut stopped) = (0, 0);
    let tail = read_until(&mut ev, |e| {
        if order_status(e) == Some(pb::OrderStatus::Canceled) {
            canceled += 1;
        }
        if strategy_state(e) == Some(pb::StrategyState::Stopped) {
            stopped += 1;
        }
        kind(e) == "halted"
    })
    .await;
    assert_eq!((canceled, stopped), (50, 50));
    match &tail.last().unwrap().event {
        Some(Event::Halted(x)) => {
            assert_eq!(x.canceled_orders, 50);
            assert_eq!(x.reason, "test");
        }
        other => panic!("expected halted, got {other:?}"),
    }
    assert!(h.engine.is_halted());

    // Halted: StartStrategy refused; second Halt is a no-op.
    let err = h
        .client
        .start_strategy(start_req(&sid(100), pb::Mode::Paper))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::FailedPrecondition);
    let again = h
        .client
        .halt(pb::HaltRequest { reason: "x".into() })
        .await
        .unwrap()
        .into_inner();
    assert_eq!((again.canceled_orders, again.stopped_strategies), (0, 0));

    h.client
        .resume(pb::ResumeRequest {
            reason: "ok".into(),
        })
        .await
        .unwrap();
    let r = read_until(&mut ev, |e| kind(e) == "resumed").await;
    assert_eq!(r.len(), 1, "no events between halted and resumed");
    let st = h
        .client
        .get_status(pb::GetStatusRequest {})
        .await
        .unwrap()
        .into_inner();
    assert!(!st.halted);
    assert!(st
        .strategies
        .iter()
        .all(|s| s.state == pb::StrategyState::Stopped as i32));
}

// ---------------------------------------------------------------- backtest

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Minimal single-entry stored (uncompressed) zip.
fn write_zip(path: &std::path::Path, name: &str, data: &[u8]) {
    let crc = crc32(data);
    let size = u32::try_from(data.len()).unwrap();
    let name_len = u16::try_from(name.len()).unwrap();
    let mut out = Vec::new();
    let le16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let le32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    // Local file header.
    le32(&mut out, 0x0403_4b50);
    for x in [20u16, 0, 0, 0, 0x21] {
        le16(&mut out, x);
    }
    le32(&mut out, crc);
    le32(&mut out, size);
    le32(&mut out, size);
    le16(&mut out, name_len);
    le16(&mut out, 0);
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(data);
    // Central directory.
    let cd_offset = u32::try_from(out.len()).unwrap();
    le32(&mut out, 0x0201_4b50);
    for x in [20u16, 20, 0, 0, 0, 0x21] {
        le16(&mut out, x);
    }
    le32(&mut out, crc);
    le32(&mut out, size);
    le32(&mut out, size);
    for x in [name_len, 0, 0, 0, 0] {
        le16(&mut out, x);
    }
    le32(&mut out, 0);
    le32(&mut out, 0);
    out.extend_from_slice(name.as_bytes());
    let cd_size = u32::try_from(out.len()).unwrap() - cd_offset;
    // End of central directory.
    le32(&mut out, 0x0605_4b50);
    for x in [0u16, 0, 1, 1] {
        le16(&mut out, x);
    }
    le32(&mut out, cd_size);
    le32(&mut out, cd_offset);
    le16(&mut out, 0);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, out).unwrap();
}

fn write_month(dir: &std::path::Path, minutes: i64) {
    let mut csv = String::new();
    for i in 0..minutes {
        // Saw-tooth price between 42000 and 42990.
        let px = Decimal::from(42_000 + (i % 100) * 10);
        let open = T0 + i * MIN;
        csv.push_str(&format!(
            "{open},{px},{px},{px},{px},1.5,{},{},10,0.7,{},0\n",
            open + MIN - 1,
            px * dec!(1.5),
            px * dec!(0.7)
        ));
    }
    let path = makerbook_backtest::month_path(dir, &btc(), 2024, 1);
    write_zip(&path, "BTCUSDT-1m-2024-01.csv", csv.as_bytes());
}

fn backtest_req(start_ms: TsMs, end_ms: TsMs) -> pb::RunBacktestRequest {
    pb::RunBacktestRequest {
        run_id: sid(7),
        kind: pb::StrategyKind::Dca.into(),
        symbol: "BTCUSDT".into(),
        interval: pb::Interval::Interval1h.into(),
        params_json:
            r#"{"quote_amount":"25","every_n_candles":1,"max_buys":null,"limit_offset_bps":"0"}"#
                .into(),
        risk_limits: Some(risk_limits()),
        start_ms,
        end_ms,
        initial_quote: "1000".into(),
        fee_maker_bps: String::new(),
        fee_taker_bps: String::new(),
        slippage_bps: "1".into(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn run_backtest_streams_progress_then_result() {
    let mut h = harness(false).await;
    write_month(h._dir.path(), 2 * 24 * 60);
    let mut s = h
        .client
        .run_backtest(backtest_req(T0, T0 + 24 * 60 * MIN))
        .await
        .unwrap()
        .into_inner();
    let mut updates = Vec::new();
    while let Some(u) = tokio::time::timeout(WAIT, s.next()).await.unwrap() {
        updates.push(u.unwrap().update.unwrap());
    }
    use pb::backtest_update::Update;
    assert!(matches!(updates.first(), Some(Update::Progress(_))));
    let progress = updates
        .iter()
        .filter_map(|u| match u {
            Update::Progress(p) => Some(p),
            _ => None,
        })
        .collect::<Vec<_>>();
    let last = progress.last().unwrap();
    assert_eq!((last.processed_candles, last.total_candles), (1440, 1440));
    assert!(updates.iter().any(|u| matches!(u, Update::Equity(_))));
    let results = updates
        .iter()
        .filter(|u| matches!(u, Update::Result(_)))
        .count();
    assert_eq!(results, 1);
    match updates.last().unwrap() {
        Update::Result(m) => {
            assert_eq!(m.initial_equity.parse::<Decimal>().unwrap(), dec!(1000));
            assert!(m.final_equity.parse::<Decimal>().is_ok());
        }
        other => panic!("expected result last, got {other:?}"),
    }

    // A month that is not on disk → FAILED_PRECONDITION naming the path.
    let feb = T0 + 31 * 24 * 60 * MIN;
    let err = h
        .client
        .run_backtest(backtest_req(feb, feb + 60 * MIN))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::FailedPrecondition);
    assert!(
        err.message().contains("BTCUSDT-1m-2024-02.zip"),
        "{}",
        err.message()
    );

    let mut bad = backtest_req(T0, T0 + MIN);
    bad.kind = 0;
    assert_eq!(
        h.client.run_backtest(bad).await.unwrap_err().code(),
        Code::InvalidArgument
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_exchange_credentials_testnet_only_and_redacted() {
    let mut h = harness(false).await;
    let req = pb::SetExchangeCredentialsRequest {
        exchange: "binance".into(),
        testnet: false,
        api_key: "fake-test-key-1".into(),
        api_secret: "fake-test-secret-1".into(),
    };
    let dbg = format!("{req:?}");
    assert!(
        !dbg.contains("fake-test-key-1") && !dbg.contains("fake-test-secret-1"),
        "{dbg}"
    );
    let err = h
        .client
        .set_exchange_credentials(req.clone())
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::InvalidArgument);
    assert!(!err.message().contains("fake-test-key-1"));
    let mut ok = req;
    ok.testnet = true;
    h.client.set_exchange_credentials(ok).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stream_market_forwards_tob_trades_candles() {
    let mut h = harness(false).await;
    let mut s = h
        .client
        .stream_market(pb::StreamMarketRequest {
            symbol: "BTCUSDT".into(),
            interval: pb::Interval::Interval1m.into(),
        })
        .await
        .unwrap()
        .into_inner();
    h.md.set_tob(dec!(100), dec!(101));
    h.md.trade(1, dec!(100.5));
    h.md.candle(0, dec!(100.5));
    use pb::market_update::Update;
    let (mut tob, mut trade, mut candle) = (false, false, false);
    while !(tob && trade && candle) {
        let u = tokio::time::timeout(WAIT, s.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match u.update.unwrap() {
            Update::TopOfBook(t) => {
                assert_eq!((t.bid_price.as_str(), t.ask_price.as_str()), ("100", "101"));
                tob = true;
            }
            Update::Trade(t) => {
                assert_eq!(t.price, "100.5");
                trade = true;
            }
            Update::Candle(c) => {
                assert!(c.closed);
                candle = true;
            }
        }
    }
    let mut bad = pb::StreamMarketRequest {
        symbol: "BTCUSDT".into(),
        interval: 0,
    };
    assert_eq!(
        h.client
            .stream_market(bad.clone())
            .await
            .unwrap_err()
            .code(),
        Code::InvalidArgument
    );
    bad.interval = pb::Interval::Interval1m.into();
    bad.symbol = "x".into();
    assert!(h.client.stream_market(bad).await.is_err());
}

// ---------------------------------------------------------------- live (fake testnet)

/// Scripted testnet venue: market data from the shared FakeMarketData, in-memory orders, a
/// user stream the test pushes execution reports into.
struct FakeLive {
    md: Arc<FakeMarketData>,
    orders: Mutex<Vec<Order>>,
    cancels: AtomicU64,
    streams: Mutex<Vec<mpsc::UnboundedSender<UserStreamEvent>>>,
    /// What apiRestrictions answers (mainnet tests).
    restrictions: Mutex<Result<ApiRestrictions, ExchangeError>>,
}

impl FakeLive {
    fn new(md: Arc<FakeMarketData>) -> Arc<Self> {
        Arc::new(Self {
            md,
            orders: Mutex::new(Vec::new()),
            cancels: AtomicU64::new(0),
            streams: Mutex::new(Vec::new()),
            restrictions: Mutex::new(Err(ExchangeError::Unsupported("apiRestrictions"))),
        })
    }

    fn push(&self, ev: UserStreamEvent) {
        for tx in self.streams.lock().unwrap().iter() {
            let _ = tx.send(ev.clone());
        }
    }

    /// Fully fills the first order on the "exchange" and reports it on the user stream.
    fn fill_first(&self) {
        let mut orders = self.orders.lock().unwrap();
        let o = &mut orders[0];
        o.filled_qty = o.qty;
        o.status = OrderStatus::Filled;
        o.avg_fill_price = o.price;
        let fill = Fill {
            fill_id: "9001".into(),
            client_order_id: o.client_order_id.clone(),
            strategy_id: None,
            symbol: o.symbol.clone(),
            side: o.side,
            price: o.price.unwrap(),
            qty: o.qty,
            fee: dec!(0.01),
            fee_asset: "USDT".into(),
            liquidity: Liquidity::Maker,
            mode: Mode::Live,
            ts_ms: T0 + 1,
        };
        let order = o.clone();
        drop(orders);
        self.push(UserStreamEvent::Execution {
            order,
            fill: Some(fill),
        });
    }
}

#[async_trait::async_trait]
impl MarketData for FakeLive {
    fn exchange(&self) -> &'static str {
        "binance"
    }
    async fn subscribe(&self, s: &Symbol, k: &[StreamKind]) -> Result<MarketStream, ExchangeError> {
        self.md.subscribe(s, k).await
    }
    async fn depth_snapshot(&self, s: &Symbol, l: u16) -> Result<BookSnapshot, ExchangeError> {
        self.md.depth_snapshot(s, l).await
    }
    async fn klines(
        &self,
        s: &Symbol,
        i: Interval,
        a: TsMs,
        b: TsMs,
        l: u16,
    ) -> Result<Vec<Candle>, ExchangeError> {
        self.md.klines(s, i, a, b, l).await
    }
    async fn symbol_rules(&self, s: &Symbol) -> Result<SymbolRules, ExchangeError> {
        self.md.symbol_rules(s).await
    }
}

#[async_trait::async_trait]
impl Exchange for FakeLive {
    async fn place_order(&self, req: &OrderRequest) -> Result<Order, ExchangeError> {
        let mut orders = self.orders.lock().unwrap();
        let o = Order {
            client_order_id: req.client_order_id.clone(),
            exchange_order_id: Some(format!("{}", orders.len() + 1)),
            strategy_id: None,
            symbol: req.symbol.clone(),
            side: req.side,
            order_type: req.order_type,
            time_in_force: req.time_in_force,
            price: req.price,
            qty: req.qty,
            filled_qty: Decimal::ZERO,
            avg_fill_price: None,
            status: OrderStatus::New,
            mode: Mode::Live,
            reject_reason: None,
            created_ms: req.ts_ms,
            updated_ms: req.ts_ms,
        };
        orders.push(o.clone());
        Ok(o)
    }
    async fn cancel_order(&self, _: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        let mut orders = self.orders.lock().unwrap();
        match orders.iter_mut().find(|o| &o.client_order_id == id) {
            Some(o) if o.status.is_open() => {
                o.status = OrderStatus::Canceled;
                Ok(o.clone())
            }
            _ => Err(ExchangeError::Rejected {
                code: -2011,
                message: "Unknown order sent.".into(),
            }),
        }
    }
    async fn get_order(&self, _: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError> {
        self.orders
            .lock()
            .unwrap()
            .iter()
            .find(|o| &o.client_order_id == id)
            .cloned()
            .ok_or_else(|| ExchangeError::NotFound(id.as_str().into()))
    }
    async fn open_orders(&self, _: &Symbol) -> Result<Vec<Order>, ExchangeError> {
        Ok(self
            .orders
            .lock()
            .unwrap()
            .iter()
            .filter(|o| o.status.is_open())
            .cloned()
            .collect())
    }
    async fn my_fills(&self, _: &Symbol, _: TsMs) -> Result<Vec<Fill>, ExchangeError> {
        Ok(vec![])
    }
    async fn balances(&self) -> Result<Vec<Balance>, ExchangeError> {
        Ok(vec![Balance {
            asset: "USDT".into(),
            free: dec!(10000),
            locked: dec!(0),
        }])
    }
}

/// No filters (Unsupported): the engine relies on SymbolRules.
impl SymbolFilterSource for FakeLive {}

#[async_trait::async_trait]
impl KeyPermissionSource for FakeLive {
    async fn api_restrictions(&self) -> Result<ApiRestrictions, ExchangeError> {
        self.restrictions.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl UserDataSource for FakeLive {
    async fn user_stream(&self) -> Result<UserStream, ExchangeError> {
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = tx.send(UserStreamEvent::Subscribed);
        self.streams.lock().unwrap().push(tx);
        Ok(Box::pin(UnboundedReceiverStream::new(rx)))
    }
}

struct LiveHarness {
    h: Harness,
    venue: Arc<FakeLive>,
    keys: Arc<Mutex<Vec<String>>>,
}

async fn live_harness() -> LiveHarness {
    let md = Arc::new(FakeMarketData::default());
    let venue = FakeLive::new(Arc::clone(&md));
    let keys = Arc::new(Mutex::new(Vec::new()));
    let (v, k) = (Arc::clone(&venue), Arc::clone(&keys));
    let factory: ExchangeFactory = Arc::new(move |c: &TestnetCredentials| {
        k.lock().unwrap().push(c.api_key.clone());
        let ex: Arc<dyn LiveExchange> = v.clone();
        Ok(ex)
    });
    let mut h = harness_with(true, Some(factory)).await;
    // The engine's paper market data and the fake venue share one scripted feed.
    h.md = md;
    LiveHarness { h, venue, keys }
}

fn creds_req(key: &str, testnet: bool) -> pb::SetExchangeCredentialsRequest {
    pb::SetExchangeCredentialsRequest {
        exchange: "binance".into(),
        testnet,
        api_key: key.into(),
        api_secret: "fake-test-secret".into(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_strategy_places_order_and_events_flow() {
    let LiveHarness { mut h, venue, keys } = live_harness().await;
    let mut ev = events(&mut h.client, "", 0).await;
    let err = h
        .client
        .start_strategy(start_req(&sid(1), pb::Mode::Live))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::FailedPrecondition);
    assert!(err.message().contains("no testnet credentials"));
    let err = h
        .client
        .set_exchange_credentials(creds_req("fake-key-1", false))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::InvalidArgument);
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();

    let resp = h
        .client
        .start_strategy(start_req(&sid(1), pb::Mode::Live))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(resp.state, pb::StrategyState::Running as i32);
    assert_eq!(keys.lock().unwrap().clone(), vec!["fake-key-1".to_string()]);

    h.md.set_tob(dec!(50000), dec!(50001));
    h.md.candle(0, dec!(50000));
    let mut got = read_until(&mut ev, |e| order_status(e) == Some(pb::OrderStatus::New)).await;
    match &got.last().unwrap().event {
        Some(Event::OrderUpdate(o)) => {
            assert_eq!(o.mode, pb::Mode::Live as i32);
            assert_eq!(o.exchange_order_id.as_deref(), Some("1"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(venue.orders.lock().unwrap().len(), 1);

    venue.fill_first();
    got.extend(read_until(&mut ev, |e| kind(e) == "position").await);
    let kinds: Vec<&str> = got.iter().map(kind).collect();
    assert_eq!(
        kinds,
        vec![
            "strategy_status",
            "strategy_status",
            "signal",
            "order_update",
            "fill",
            "order_update",
            "position"
        ]
    );
    assert_eq!(order_status(&got[5]), Some(pb::OrderStatus::Filled));
    match &got[4].event {
        Some(Event::Fill(f)) => {
            assert_eq!(f.fill_id, "9001");
            assert_eq!(f.strategy_id.as_deref(), Some(sid(1).as_str()));
        }
        other => panic!("{other:?}"),
    }

    // New credentials → the venue is rebuilt with them.
    h.client
        .set_exchange_credentials(creds_req("fake-key-2", true))
        .await
        .unwrap();
    assert_eq!(
        keys.lock().unwrap().clone(),
        vec!["fake-key-1".to_string(), "fake-key-2".to_string()]
    );
    let st = h
        .client
        .get_status(pb::GetStatusRequest {})
        .await
        .unwrap()
        .into_inner();
    assert_eq!(st.strategies[0].mode, pb::Mode::Live as i32);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn halt_cancels_live_orders_under_one_second() {
    let LiveHarness { mut h, venue, .. } = live_harness().await;
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    h.client
        .start_strategy(start_req(&sid(1), pb::Mode::Live))
        .await
        .unwrap();
    h.md.set_tob(dec!(50000), dec!(50001));
    h.md.candle(0, dec!(50000));
    read_until(&mut ev, |e| order_status(e) == Some(pb::OrderStatus::New)).await;

    let t = Instant::now();
    let resp = h
        .client
        .halt(pb::HaltRequest {
            reason: "test".into(),
        })
        .await
        .unwrap()
        .into_inner();
    let elapsed = t.elapsed();
    assert!(elapsed < Duration::from_secs(1), "halt took {elapsed:?}");
    assert_eq!(resp.canceled_orders, 1);
    assert_eq!(resp.stopped_strategies, 1);
    assert!(venue.cancels.load(Ordering::SeqCst) >= 1);
    assert_eq!(
        venue.orders.lock().unwrap()[0].status,
        OrderStatus::Canceled
    );
    let tail = read_until(&mut ev, |e| kind(e) == "halted").await;
    assert!(tail
        .iter()
        .any(|e| order_status(e) == Some(pb::OrderStatus::Canceled)));
}

/// Q-09 overnight finding: after an engine restart nobody owns the previous run's resting
/// live orders; halt must still cancel them (C4 §6), and only makerbook ("mb") ids.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn halt_cancels_untracked_leftover_live_orders() {
    let LiveHarness { mut h, venue, .. } = live_harness().await;
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    let orphan = leftover_order(&venue, "mb0190a1b2c3d47e5f8a9b0000000000aa").await;
    let foreign = leftover_order(&venue, "manual-order-1").await;

    let t = Instant::now();
    let resp = h
        .client
        .halt(pb::HaltRequest {
            reason: "test".into(),
        })
        .await
        .unwrap()
        .into_inner();
    let elapsed = t.elapsed();
    assert!(elapsed < Duration::from_secs(1), "halt took {elapsed:?}");
    assert_eq!(resp.canceled_orders, 1);
    let status = |id: &ClientOrderId| {
        venue
            .orders
            .lock()
            .unwrap()
            .iter()
            .find(|o| &o.client_order_id == id)
            .unwrap()
            .status
    };
    assert_eq!(status(&orphan), OrderStatus::Canceled);
    assert_eq!(status(&foreign), OrderStatus::New);
    let tail = read_until(&mut ev, |e| kind(e) == "halted").await;
    assert!(tail
        .iter()
        .any(|e| event_order_id(e) == Some(orphan.as_str())
            && order_status(e) == Some(pb::OrderStatus::Canceled)));
}

/// Waits until the credential warm-up has the live executor and user stream running.
async fn wait_warm(ev: &mut Streaming<pb::EngineEvent>, venue: &FakeLive, id: &ClientOrderId) {
    read_until(ev, |e| {
        kind(e) == "order_update" && event_order_id(e) == Some(id.as_str())
    })
    .await;
    for _ in 0..200 {
        if !venue.streams.lock().unwrap().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("user stream never subscribed");
}

/// Option B (C4 §4): with credentials set and no strategy running, a leftover makerbook
/// order is watched; its fill is reported (no strategy_id) for the API to record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leftover_order_fill_is_reported_without_any_strategy() {
    let LiveHarness { mut h, venue, .. } = live_harness().await;
    let left = leftover_order(&venue, "mb0190a1b2c3d47e5f8a9b0000000000b1").await;
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    wait_warm(&mut ev, &venue, &left).await;

    venue.fill_first();
    let got = read_until(&mut ev, |e| {
        kind(e) == "order_update" && order_status(e) == Some(pb::OrderStatus::Filled)
    })
    .await;
    let mine: Vec<(&str, Option<&str>)> = got
        .iter()
        .filter(|e| event_order_id(e) == Some(left.as_str()))
        .map(|e| (kind(e), event_strategy(e)))
        .collect();
    assert_eq!(mine, vec![("fill", None), ("order_update", None)]);
}

/// Option B: a strategy restarted with a restored position does not apply again a claimed
/// fill that is already in that position (ts_ms <= position.updated_ms).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claimed_fill_already_in_position_is_not_applied_twice() {
    let LiveHarness { mut h, venue, .. } = live_harness().await;
    let left = leftover_order(&venue, "mb0190a1b2c3d47e5f8a9b0000000000b2").await;
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    wait_warm(&mut ev, &venue, &left).await;
    venue.fill_first(); // ts T0 + 1, qty 0.002 @ 40000
    read_until(&mut ev, |e| {
        order_status(e) == Some(pb::OrderStatus::Filled)
    })
    .await;

    let s1 = sid(1);
    let mut req = start_req(&s1, pb::Mode::Live);
    req.owned_client_order_ids = vec![left.as_str().into()];
    req.initial_position = Some(pb::Position {
        strategy_id: s1.clone(),
        symbol: "BTCUSDT".into(),
        qty: "0.002".into(),
        avg_entry_price: "40000".into(),
        realized_pnl: "0".into(),
        fees_paid_quote: "0.01".into(),
        updated_ms: T0 + 1,
        other_fees: Default::default(),
    });
    h.client.start_strategy(req).await.unwrap();
    // The replay (fill, then filled order_update) arrives with the strategy...
    let got = read_until(&mut ev, |e| {
        kind(e) == "order_update"
            && event_strategy(e) == Some(s1.as_str())
            && order_status(e) == Some(pb::OrderStatus::Filled)
    })
    .await;
    assert!(got
        .iter()
        .any(|e| kind(e) == "fill" && event_strategy(e) == Some(s1.as_str())));
    // ...but the position keeps the restored quantity.
    let st = h
        .client
        .get_status(pb::GetStatusRequest {})
        .await
        .unwrap()
        .into_inner();
    let rt = st.strategies.iter().find(|s| s.strategy_id == s1).unwrap();
    assert_eq!(rt.position.as_ref().unwrap().qty, "0.002");
}

/// An order left on the "exchange" by a previous engine run (the exchange knows no strategy).
async fn leftover_order(venue: &FakeLive, id: &str) -> ClientOrderId {
    let id = ClientOrderId::parse(id).unwrap();
    venue
        .place_order(&OrderRequest {
            client_order_id: id.clone(),
            strategy_id: None,
            symbol: btc(),
            side: makerbook_domain::Side::Buy,
            order_type: makerbook_domain::OrderType::LimitMaker,
            time_in_force: makerbook_domain::TimeInForce::Gtc,
            qty: dec!(0.002),
            price: Some(dec!(40000)),
            mode: Mode::Live,
            ts_ms: T0 - MIN,
        })
        .await
        .unwrap();
    id
}

fn event_order_id(e: &pb::EngineEvent) -> Option<&str> {
    match &e.event {
        Some(Event::OrderUpdate(o)) => Some(o.client_order_id.as_str()),
        Some(Event::Fill(f)) => Some(f.client_order_id.as_str()),
        _ => None,
    }
}

fn event_strategy(e: &pb::EngineEvent) -> Option<&str> {
    match &e.event {
        Some(Event::OrderUpdate(o)) => o.strategy_id.as_deref(),
        Some(Event::Fill(f)) => f.strategy_id.as_deref(),
        Some(Event::Position(p)) => Some(p.strategy_id.as_str()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_restart_owned_orders_events_carry_strategy_once() {
    let LiveHarness { mut h, venue, .. } = live_harness().await;
    let owned = leftover_order(&venue, "mb-owned-1").await;
    let other = leftover_order(&venue, "mb-other-1").await;
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();

    let mut bad = start_req(&sid(1), pb::Mode::Live);
    bad.owned_client_order_ids = vec!["not valid!".into()];
    let err = h.client.start_strategy(bad).await.unwrap_err();
    assert_eq!(err.code(), Code::InvalidArgument);

    let mut req = start_req(&sid(1), pb::Mode::Live);
    req.owned_client_order_ids = vec![owned.as_str().into(), "mb-unknown-1".into()];
    h.client.start_strategy(req).await.unwrap();
    let mut got = read_until(&mut ev, |e| kind(e) == "order_update").await;

    // GetStatus counts the owned order as the strategy's open order.
    let st = h
        .client
        .get_status(pb::GetStatusRequest {})
        .await
        .unwrap()
        .into_inner();
    let rt = st
        .strategies
        .iter()
        .find(|s| s.strategy_id == sid(1))
        .unwrap();
    let open: Vec<&str> = rt
        .open_orders
        .iter()
        .map(|o| o.client_order_id.as_str())
        .collect();
    assert_eq!(open, vec![owned.as_str()]);

    // A resubscribe reconciles again: nothing is repeated. Then the owned order fills.
    venue.push(UserStreamEvent::Subscribed);
    venue.fill_first();
    got.extend(read_until(&mut ev, |e| kind(e) == "position").await);
    // C4 §4: leftover makerbook orders nobody owns are reported without a strategy (the
    // forwarder's snapshot may also show the owned order before the claim). Owned events
    // follow exactly once, with the strategy.
    let (owned_evs, unowned_evs): (Vec<&pb::EngineEvent>, Vec<&pb::EngineEvent>) = got
        .iter()
        .filter(|e| kind(e) != "strategy_status")
        .partition(|e| event_strategy(e).is_some());
    assert!(unowned_evs.iter().all(|e| kind(e) == "order_update"
        && [Some(owned.as_str()), Some(other.as_str())].contains(&event_order_id(e))));
    let tail: Vec<(&str, Option<&str>, Option<&str>)> = owned_evs
        .iter()
        .map(|e| (kind(e), event_order_id(e), event_strategy(e)))
        .collect();
    let s1 = sid(1);
    assert_eq!(
        tail,
        vec![
            ("order_update", Some(owned.as_str()), Some(s1.as_str())),
            ("fill", Some(owned.as_str()), Some(s1.as_str())),
            ("order_update", Some(owned.as_str()), Some(s1.as_str())),
            ("position", None, Some(s1.as_str())),
        ]
    );
    assert_eq!(
        order_status(owned_evs[owned_evs.len() - 2]),
        Some(pb::OrderStatus::Filled)
    );
    assert!(owned_evs
        .iter()
        .all(|e| event_order_id(e) != Some(other.as_str())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paper_ignores_owned_client_order_ids() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let mut req = start_req(&sid(1), pb::Mode::Paper);
    req.owned_client_order_ids = vec!["not valid!".into(), "mb-owned-1".into()];
    h.client.start_strategy(req).await.unwrap();
    read_until(&mut ev, |e| {
        strategy_state(e) == Some(pb::StrategyState::Running)
    })
    .await;
    let st = h
        .client
        .get_status(pb::GetStatusRequest {})
        .await
        .unwrap()
        .into_inner();
    assert!(st.strategies[0].open_orders.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_stops_strategies_without_cancelling_live_orders() {
    let LiveHarness { mut h, venue, .. } = live_harness().await;
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    h.client
        .start_strategy(start_req(&sid(1), pb::Mode::Live))
        .await
        .unwrap();
    h.md.set_tob(dec!(50000), dec!(50001));
    h.md.candle(0, dec!(50000));
    read_until(&mut ev, |e| order_status(e) == Some(pb::OrderStatus::New)).await;

    h.engine.shutdown().await;
    let got = read_until(&mut ev, |e| {
        strategy_state(e) == Some(pb::StrategyState::Stopped)
    })
    .await;
    // Engine-initiated: marked so the API auto-resumes it on the next engine run.
    let Some(Event::StrategyStatus(st)) = &got.last().unwrap().event else {
        unreachable!()
    };
    assert_eq!(
        st.message.as_deref(),
        Some(makerbook_engine::SHUTDOWN_STOP_MESSAGE)
    );
    assert_eq!(venue.cancels.load(Ordering::SeqCst), 0);
    assert_eq!(venue.orders.lock().unwrap()[0].status, OrderStatus::New);
    assert!(!h.engine.is_halted());
}

// ---------------------------------------------------------------- backfill (F6)

async fn market_stream(h: &mut Harness) -> Streaming<pb::MarketUpdate> {
    h.client
        .stream_market(pb::StreamMarketRequest {
            symbol: "BTCUSDT".into(),
            interval: pb::Interval::Interval1m.into(),
        })
        .await
        .unwrap()
        .into_inner()
}

async fn next_candle(s: &mut Streaming<pb::MarketUpdate>) -> pb::Candle {
    use pb::market_update::Update;
    loop {
        let u = tokio::time::timeout(WAIT, s.next())
            .await
            .expect("timed out")
            .expect("stream ended")
            .expect("stream error");
        if let Some(Update::Candle(c)) = u.update {
            return c;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stream_market_sends_backfill_oldest_first_then_live() {
    let mut h = harness_backfill(false, None, 3).await;
    // 5 closed bars before T0 (the engine clock); only the last 3 are sent.
    *h.md.klines.lock().unwrap() = (-5..0).map(|i| candle_1m(i, dec!(100))).collect();
    let mut s = market_stream(&mut h).await;
    for i in -3..0 {
        let c = next_candle(&mut s).await;
        assert!(c.closed);
        assert_eq!(c.open_time_ms, T0 + i * MIN);
    }
    h.md.candle(0, dec!(101));
    let live = next_candle(&mut s).await;
    assert_eq!((live.open_time_ms, live.close.as_str()), (T0, "101"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stream_market_backfill_from_header_reaches_back_further() {
    let mut h = harness_backfill(false, None, 2).await;
    *h.md.klines.lock().unwrap() = (-5..0).map(|i| candle_1m(i, dec!(100))).collect();
    let mut req = tonic::Request::new(pb::StreamMarketRequest {
        symbol: "BTCUSDT".into(),
        interval: pb::Interval::Interval1m.into(),
    });
    req.metadata_mut().insert(
        "x-backfill-from-ms",
        (T0 - 5 * MIN).to_string().parse().unwrap(),
    );
    let mut s = h.client.stream_market(req).await.unwrap().into_inner();
    for i in -5..0 {
        assert_eq!(next_candle(&mut s).await.open_time_ms, T0 + i * MIN);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stream_market_backfill_failure_is_live_only() {
    let mut h = harness_backfill(false, None, 3).await;
    *h.md.klines.lock().unwrap() = (-5..0).map(|i| candle_1m(i, dec!(100))).collect();
    h.md.klines_fail.store(true, Ordering::SeqCst);
    let mut s = market_stream(&mut h).await;
    h.md.candle(0, dec!(101));
    assert_eq!(next_candle(&mut s).await.open_time_ms, T0);
}

// ---------------------------------------------------------------- testnet feed metrics (F8)

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn testnet_feed_reports_ws_lag_to_metrics() {
    let LiveHarness { mut h, .. } = live_harness().await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    h.client
        .start_strategy(start_req(&sid(1), pb::Mode::Live))
        .await
        .unwrap();
    assert_eq!(h.engine.metrics().ws_lag.get_sample_count(), 0);
    // h.md only feeds the testnet venue here; the paper market data is a separate fake.
    h.md.trade(1, dec!(50000));
    let deadline = Instant::now() + WAIT;
    while h.engine.metrics().ws_lag.get_sample_count() == 0 {
        assert!(
            Instant::now() < deadline,
            "no ws lag sample from the testnet feed"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------------------------------------------------------------- shutdown (D-004)

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_ends_open_streams_and_server_returns() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = EngineConfig {
        listen: addr,
        live_enabled: false,
        fees: FeeSchedule {
            maker_bps: dec!(10),
            taker_bps: dec!(10),
        },
        data_dir: dir.path().to_path_buf(),
        event_buffer: 10_000,
        backfill_candles: 0,
        max_tob_age_ms: makerbook_engine::config::DEFAULT_MAX_TOB_AGE_MS,
        order_ttl_candles: makerbook_engine::config::DEFAULT_ORDER_TTL_CANDLES,
        venue: Venue::Testnet,
        mainnet_max_at_risk_quote: makerbook_engine::mainnet::MAINNET_MAX_AT_RISK_QUOTE,
    };
    let md = Arc::new(FakeMarketData::default());
    let engine = Engine::new(config, md.clone(), Arc::new(ManualClock::new(T0)));
    let (stop, stop_rx) = oneshot::channel::<()>();
    let shutdown_engine = Arc::clone(&engine);
    // Same shape as main: signal, then Engine::shutdown.
    let server = tokio::spawn(makerbook_engine::serve_with_listener(
        Arc::clone(&engine),
        listener,
        async move {
            let _ = stop_rx.await;
            shutdown_engine.shutdown().await;
        },
    ));
    let mut client = EngineServiceClient::connect(format!("http://{addr}"))
        .await
        .unwrap();
    let mut ev = events(&mut client, "", 0).await;
    let mut market = client
        .stream_market(pb::StreamMarketRequest {
            symbol: "BTCUSDT".into(),
            interval: pb::Interval::Interval1m.into(),
        })
        .await
        .unwrap()
        .into_inner();
    md.candle(0, dec!(100));
    next_candle(&mut market).await;
    assert_eq!(engine.open_streams(), (1, 1));

    let t = Instant::now();
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .expect("server did not stop within 2 s")
        .unwrap()
        .unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));

    let st = loop {
        match tokio::time::timeout(WAIT, market.next()).await.unwrap() {
            Some(Ok(_)) => continue,
            Some(Err(st)) => break st,
            None => panic!("stream ended without a status"),
        }
    };
    assert_eq!(st.code(), Code::Unavailable);
    assert_eq!(st.message(), "engine shutting down");
    let st = loop {
        match tokio::time::timeout(WAIT, ev.next()).await.unwrap() {
            Some(Ok(_)) => continue,
            Some(Err(st)) => break st,
            None => panic!("stream ended without a status"),
        }
    };
    assert_eq!(st.code(), Code::Unavailable);
    assert_eq!(engine.open_streams(), (0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_after_shutdown_are_unavailable() {
    let mut h = harness(false).await;
    h.engine.shutdown().await;
    let err = h
        .client
        .stream_events(pb::StreamEventsRequest {
            engine_run_id: String::new(),
            after_seq: 0,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::Unavailable);
    let err = h
        .client
        .stream_market(pb::StreamMarketRequest {
            symbol: "BTCUSDT".into(),
            interval: pb::Interval::Interval1m.into(),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::Unavailable);
}

// ---------------------------------------------------------------- mainnet guards (approved 2026-12-20)

fn mainnet() -> Venue {
    Venue::from_lookup(|k| match k {
        "MAKERBOOK_VENUE" => Some("mainnet".into()),
        "MAKERBOOK_ALLOW_MAINNET" => Some("1".into()),
        _ => None,
    })
    .unwrap()
}

fn safe_key() -> ApiRestrictions {
    ApiRestrictions {
        ip_restrict: true,
        enable_withdrawals: false,
        enable_internal_transfer: false,
        permits_universal_transfer: false,
        enable_margin: false,
        enable_futures: false,
        enable_spot_and_margin_trading: true,
    }
}

/// Live harness on the mainnet venue (the fake venue; no network).
async fn mainnet_harness() -> LiveHarness {
    let md = Arc::new(FakeMarketData::default());
    let venue = FakeLive::new(Arc::clone(&md));
    let keys = Arc::new(Mutex::new(Vec::new()));
    let (v, k) = (Arc::clone(&venue), Arc::clone(&keys));
    let factory: ExchangeFactory = Arc::new(move |c: &TestnetCredentials| {
        k.lock().unwrap().push(c.api_key.clone());
        let ex: Arc<dyn LiveExchange> = v.clone();
        Ok(ex)
    });
    let mut h = harness_venue(true, Some(factory), 0, mainnet()).await;
    h.md = md;
    LiveHarness { h, venue, keys }
}

const TV_PARAMS: &str = r#"{"sma_period":20,"target_vol":"2","vol_lookback":20,"band":"0.1"}"#;

fn candle_1h(i: i64, close: Decimal) -> Candle {
    let mut c = candle_1m(0, close);
    c.interval = Interval::H1;
    c.open_time_ms = T0 + i * 60 * MIN;
    c.close_time_ms = c.open_time_ms + 60 * MIN - 1;
    c
}

fn tv_req(id: &str, quote: &str) -> pb::StartStrategyRequest {
    let mut r = start_req(id, pb::Mode::Live);
    r.kind = pb::StrategyKind::TrendVol.into();
    r.interval = pb::Interval::Interval1h.into();
    r.params_json = TV_PARAMS.into();
    r.initial_quote_balance = quote.into();
    r
}

/// Warmup: 21 flat hourly bars before T0; then the 1m candles of hour 0 closing at 101 make
/// trend_vol go fully long (close > SMA, low vol → target 1) and emit a buy.
fn tv_warmup(h: &Harness) {
    *h.md.klines.lock().unwrap() = (-21..0).map(|i| candle_1h(i, dec!(100))).collect();
}

fn tv_hour0(h: &Harness) {
    h.md.set_tob(dec!(100.9), dec!(101));
    for i in 0..60 {
        h.md.candle(i, dec!(101));
    }
}

fn is_rejected(e: &pb::EngineEvent) -> Option<String> {
    match &e.event {
        Some(Event::RiskRejected(r)) => Some(r.reason.clone()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mainnet_refuses_unsafe_keys_and_stores_only_safe_ones() {
    let LiveHarness { mut h, venue, .. } = mainnet_harness().await;
    // Every unsafe permission (and an unverifiable key) is refused and not stored.
    let mut cases: Vec<(Result<ApiRestrictions, ExchangeError>, &str)> = Vec::new();
    let mut r = safe_key();
    r.enable_withdrawals = true;
    cases.push((Ok(r), "enableWithdrawals"));
    let mut r = safe_key();
    r.enable_internal_transfer = true;
    cases.push((Ok(r), "enableInternalTransfer"));
    let mut r = safe_key();
    r.enable_margin = true;
    cases.push((Ok(r), "enableMargin"));
    let mut r = safe_key();
    r.enable_futures = true;
    cases.push((Ok(r), "enableFutures"));
    let mut r = safe_key();
    r.enable_spot_and_margin_trading = false;
    cases.push((Ok(r), "enableSpotAndMarginTrading"));
    let mut r = safe_key();
    r.ip_restrict = false;
    cases.push((Ok(r), "ipRestrict"));
    cases.push((Err(ExchangeError::Timeout), "could not verify"));
    for (answer, needle) in cases {
        *venue.restrictions.lock().unwrap() = answer;
        let err = h
            .client
            .set_exchange_credentials(creds_req("fake-key-1", true))
            .await
            .unwrap_err();
        assert_eq!(err.code(), Code::FailedPrecondition);
        assert!(
            err.message().contains(needle),
            "{needle}: {}",
            err.message()
        );
        let err = h
            .client
            .start_strategy(tv_req(&sid(1), "25"))
            .await
            .unwrap_err();
        assert!(
            err.message().contains("no testnet credentials"),
            "{}",
            err.message()
        );
    }
    *venue.restrictions.lock().unwrap() = Ok(safe_key());
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mainnet_start_gate_kind_symbol_balance_and_single_strategy() {
    let LiveHarness { mut h, venue, .. } = mainnet_harness().await;
    *venue.restrictions.lock().unwrap() = Ok(safe_key());
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    tv_warmup(&h);
    // Kind: DCA refused.
    let err = h
        .client
        .start_strategy(start_req(&sid(1), pb::Mode::Live))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::FailedPrecondition);
    assert!(err.message().contains("trend_vol"), "{}", err.message());
    // Symbol.
    let mut r = tv_req(&sid(1), "25");
    r.symbol = "ETHUSDT".into();
    let err = h.client.start_strategy(r).await.unwrap_err();
    assert!(err.message().contains("BTCUSDT"), "{}", err.message());
    // Balance above the cap.
    let err = h
        .client
        .start_strategy(tv_req(&sid(1), "25.01"))
        .await
        .unwrap_err();
    assert!(err.message().contains("cap"), "{}", err.message());
    // Paper is unaffected on a mainnet engine.
    h.client
        .start_strategy(start_req(&sid(9), pb::Mode::Paper))
        .await
        .unwrap();
    // One live strategy OK, a second refused.
    h.client
        .start_strategy(tv_req(&sid(1), "25"))
        .await
        .unwrap();
    let err = h
        .client
        .start_strategy(tv_req(&sid(2), "10"))
        .await
        .unwrap_err();
    assert!(
        err.message().contains("another live strategy"),
        "{}",
        err.message()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mainnet_buy_within_cap_is_placed() {
    let LiveHarness { mut h, venue, .. } = mainnet_harness().await;
    *venue.restrictions.lock().unwrap() = Ok(safe_key());
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    tv_warmup(&h);
    h.client
        .start_strategy(tv_req(&sid(1), "25"))
        .await
        .unwrap();
    tv_hour0(&h);
    read_until(&mut ev, |e| order_status(e) == Some(pb::OrderStatus::New)).await;
    let orders = venue.orders.lock().unwrap().clone();
    assert_eq!(orders.len(), 1);
    let notional = orders[0].qty * dec!(101);
    assert!(notional <= dec!(25), "{notional}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mainnet_cap_refuses_buy_after_restart_with_position() {
    let LiveHarness { mut h, venue, .. } = mainnet_harness().await;
    *venue.restrictions.lock().unwrap() = Ok(safe_key());
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    // Latest warm-up close > 2 h old: no start catch-up (it would close the 0.2 BTC on the
    // flat bars); hour 0 decides.
    *h.md.klines.lock().unwrap() = (-22..-2).map(|i| candle_1h(i, dec!(100))).collect();
    // Restart: the strategy already holds 0.2 BTC (~20 USDT) plus 25 USDT quote. trend_vol
    // wants ~25 more → 45 at risk > 25: refused, nothing sent.
    let mut r = tv_req(&sid(1), "25");
    r.initial_position = Some(pb::Position {
        strategy_id: sid(1),
        symbol: "BTCUSDT".into(),
        qty: "0.2".into(),
        avg_entry_price: "100".into(),
        realized_pnl: "0".into(),
        fees_paid_quote: "0".into(),
        updated_ms: T0 - 1,
        other_fees: Default::default(),
    });
    h.client.start_strategy(r).await.unwrap();
    tv_hour0(&h);
    let got = read_until(&mut ev, |e| is_rejected(e).is_some()).await;
    let reason = got.iter().find_map(is_rejected).unwrap();
    assert!(reason.contains("mainnet cap"), "{reason}");
    assert!(reason.contains("max 25"), "{reason}");
    assert!(venue.orders.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mainnet_key_recheck_failure_halts() {
    let LiveHarness { mut h, venue, .. } = mainnet_harness().await;
    *venue.restrictions.lock().unwrap() = Ok(safe_key());
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    assert_eq!(h.engine.recheck_mainnet_key().await, Ok(()));
    assert!(!h.engine.is_halted());
    let mut r = safe_key();
    r.enable_withdrawals = true;
    *venue.restrictions.lock().unwrap() = Ok(r);
    let err = h.engine.recheck_mainnet_key().await.unwrap_err();
    assert!(err.contains("enableWithdrawals"));
    assert!(h.engine.is_halted());
    let got = read_until(&mut ev, |e| kind(e) == "halted").await;
    match &got.last().unwrap().event {
        Some(Event::Halted(x)) => assert!(x.reason.contains("mainnet key check failed")),
        other => panic!("{other:?}"),
    }
    // Even after a resume, live mainnet stays refused until a key passes again.
    h.client
        .resume(pb::ResumeRequest {
            reason: "test".into(),
        })
        .await
        .unwrap();
    tv_warmup(&h);
    let err = h
        .client
        .start_strategy(tv_req(&sid(1), "25"))
        .await
        .unwrap_err();
    assert!(
        err.message().contains("mainnet API key not verified"),
        "{}",
        err.message()
    );
}

// ---------------------------------------------------------------- trend_vol catch-up at start (approved 2026-12-21)

/// Hourly bars rising 1% each, opens at hours `range` (constant log return → vol 0 → target 1
/// once above the SMA); returns the last close.
fn tv_uptrend(h: &Harness, range: std::ops::Range<i64>) -> Decimal {
    let mut p = dec!(100);
    let mut bars = Vec::new();
    for i in range {
        p *= dec!(1.01);
        bars.push(candle_1h(i, p.round_dp(2)));
    }
    let last = bars.last().map(|c| c.close).unwrap();
    *h.md.klines.lock().unwrap() = bars;
    last
}

fn tv_paper_req(id: &str, quote: &str) -> pb::StartStrategyRequest {
    let mut r = tv_req(id, quote);
    r.mode = pb::Mode::Paper.into();
    r
}

/// Events within `d` (for "nothing happens" checks).
async fn quiet(s: &mut Streaming<pb::EngineEvent>, d: Duration) -> Vec<pb::EngineEvent> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + d;
    while let Ok(Some(Ok(e))) = tokio::time::timeout_at(deadline, s.next()).await {
        out.push(e);
    }
    out
}

fn signals(evs: &[pb::EngineEvent]) -> usize {
    evs.iter().filter(|e| kind(e) == "signal").count()
}

const QUIET: Duration = Duration::from_millis(700);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trend_vol_catches_up_latest_close_once_at_start() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let last = tv_uptrend(&h, -21..0);
    h.client
        .start_strategy(tv_paper_req(&sid(1), "150"))
        .await
        .unwrap();
    h.md.set_tob(last - dec!(0.01), last);
    let mut got = read_until(&mut ev, |e| kind(e) == "position").await;
    got.extend(quiet(&mut ev, QUIET).await);
    assert_eq!(
        signals(&got),
        1,
        "{:?}",
        got.iter().map(kind).collect::<Vec<_>>()
    );
    let fills = got.iter().filter(|e| kind(e) == "fill").count();
    assert_eq!(fills, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trend_vol_catch_up_skips_when_position_is_at_target() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let last = tv_uptrend(&h, -21..0);
    // ~99% invested already (the engine acted on that close before it restarted).
    let mut r = tv_paper_req(&sid(1), "1.5");
    r.initial_position = Some(pb::Position {
        strategy_id: sid(1),
        symbol: "BTCUSDT".into(),
        qty: "1.2".into(),
        avg_entry_price: last.to_string(),
        realized_pnl: "0".into(),
        fees_paid_quote: "0".into(),
        updated_ms: T0 - 1,
        other_fees: Default::default(),
    });
    h.client.start_strategy(r).await.unwrap();
    h.md.set_tob(last - dec!(0.01), last);
    let got = quiet(&mut ev, QUIET).await;
    assert_eq!(
        signals(&got),
        0,
        "{:?}",
        got.iter().map(kind).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trend_vol_catch_up_waits_when_latest_close_is_too_old() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    // Latest bar opened at -3 h, closed 2 h + 1 ms before now: older than 2 intervals.
    let last = tv_uptrend(&h, -24..-2);
    h.client
        .start_strategy(tv_paper_req(&sid(1), "150"))
        .await
        .unwrap();
    h.md.set_tob(last - dec!(0.01), last);
    let got = quiet(&mut ev, QUIET).await;
    assert_eq!(
        signals(&got),
        0,
        "{:?}",
        got.iter().map(kind).collect::<Vec<_>>()
    );
    // The next close decides as usual: one buy.
    let px = last + dec!(1);
    h.md.set_tob(px - dec!(0.01), px);
    for i in 0..60 {
        h.md.candle(i, px);
    }
    let mut got = read_until(&mut ev, |e| kind(e) == "position").await;
    got.extend(quiet(&mut ev, QUIET).await);
    assert_eq!(
        signals(&got),
        1,
        "{:?}",
        got.iter().map(kind).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trend_vol_restarts_do_not_repeat_the_catch_up() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let last = tv_uptrend(&h, -21..0);
    h.client
        .start_strategy(tv_paper_req(&sid(1), "150"))
        .await
        .unwrap();
    h.md.set_tob(last - dec!(0.01), last);
    let got = read_until(&mut ev, |e| kind(e) == "position").await;
    assert_eq!(signals(&got), 1);
    let mut quote = dec!(150);
    for e in &got {
        if let Some(Event::Fill(f)) = &e.event {
            quote -= f.price.parse::<Decimal>().unwrap() * f.qty.parse::<Decimal>().unwrap();
            if f.fee_asset == "USDT" {
                quote -= f.fee.parse::<Decimal>().unwrap();
            }
        }
    }
    let position = got
        .iter()
        .rev()
        .find_map(|e| match &e.event {
            Some(Event::Position(p)) => Some(p.clone()),
            _ => None,
        })
        .unwrap();
    // Restart twice from the stored state: the same close is not traded again.
    for _ in 0..2 {
        h.client
            .stop_strategy(pb::StopStrategyRequest {
                strategy_id: sid(1),
                cancel_open_orders: true,
            })
            .await
            .unwrap();
        let mut r = tv_paper_req(&sid(1), &quote.to_string());
        r.initial_position = Some(position.clone());
        h.client.start_strategy(r).await.unwrap();
        h.md.set_tob(last - dec!(0.02), last);
        h.md.set_tob(last - dec!(0.01), last);
        let got = quiet(&mut ev, QUIET).await;
        assert_eq!(
            signals(&got),
            0,
            "{:?}",
            got.iter().map(kind).collect::<Vec<_>>()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mainnet_cap_refuses_catch_up_buy() {
    let LiveHarness { mut h, venue, .. } = mainnet_harness().await;
    *venue.restrictions.lock().unwrap() = Ok(safe_key());
    let mut ev = events(&mut h.client, "", 0).await;
    h.client
        .set_exchange_credentials(creds_req("fake-key-1", true))
        .await
        .unwrap();
    let last = tv_uptrend(&h, -21..0);
    // Holds 0.1 BTC (~12 USDT) + 25 USDT; the missed close wants ~25 more → ~37 > 25.
    let mut r = tv_req(&sid(1), "25");
    r.initial_position = Some(pb::Position {
        strategy_id: sid(1),
        symbol: "BTCUSDT".into(),
        qty: "0.1".into(),
        avg_entry_price: "100".into(),
        realized_pnl: "0".into(),
        fees_paid_quote: "0".into(),
        updated_ms: T0 - 1,
        other_fees: Default::default(),
    });
    h.client.start_strategy(r).await.unwrap();
    h.md.set_tob(last - dec!(0.01), last);
    let got = read_until(&mut ev, |e| is_rejected(e).is_some()).await;
    let reason = got.iter().find_map(is_rejected).unwrap();
    assert!(reason.contains("mainnet cap"), "{reason}");
    assert!(venue.orders.lock().unwrap().is_empty());
}

// ---------------------------------------------------------------- missed closes after a suspend (approved 2026-12-21)

/// The host wakes up at `now`: the clock jumps, the market stream reports its outage, then the
/// book resyncs with a fresh top of book at `px`.
fn wake(h: &Harness, now: TsMs, px: Decimal) {
    h.clock.set(now);
    h.md.disconnect();
    h.md.depth_ts.store(now, Ordering::SeqCst);
    h.md.set_tob(px - dec!(0.01), px);
}

/// Paper trend_vol started at T0 on 21 rising hourly bars; the start catch-up buys once.
async fn tv_started(h: &mut Harness, ev: &mut Streaming<pb::EngineEvent>) -> Decimal {
    let last = tv_uptrend(h, -21..0);
    h.client
        .start_strategy(tv_paper_req(&sid(1), "150"))
        .await
        .unwrap();
    h.md.set_tob(last - dec!(0.01), last);
    let mut got = read_until(ev, |e| kind(e) == "position").await;
    got.extend(quiet(ev, QUIET).await);
    assert_eq!(signals(&got), 1, "start catch-up");
    last
}

/// Appends hourly bars opening at hours `range` to the REST history, each 10% down (below the
/// SMA: trend_vol, fully long after the start, wants to sell on any of them); returns the last
/// close.
fn tv_more(h: &Harness, range: std::ops::Range<i64>, mut p: Decimal) -> Decimal {
    let mut k = h.md.klines.lock().unwrap();
    for i in range {
        p = (p * dec!(0.9)).round_dp(2);
        k.push(candle_1h(i, p));
    }
    p
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn suspend_across_a_close_decides_it_once_after_wake() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let last = tv_started(&mut h, &mut ev).await;
    // Frozen from T0 to T0 + 1 h 5 min: hour 0 closed meanwhile, never delivered live.
    let px = tv_more(&h, 0..1, last);
    wake(&h, T0 + 65 * MIN, px);
    let mut got = read_until(&mut ev, |e| kind(e) == "signal").await;
    got.extend(quiet(&mut ev, QUIET).await);
    assert_eq!(
        signals(&got),
        1,
        "{:?}",
        got.iter().map(kind).collect::<Vec<_>>()
    );
    let ts: Vec<i64> = got
        .iter()
        .filter_map(|e| match &e.event {
            Some(Event::Signal(s)) => Some(s.ts_ms),
            _ => None,
        })
        .collect();
    assert_eq!(ts, vec![T0 + 60 * MIN - 1], "decided on hour 0's close");
    // The live feed then delivers hour 0 after all: no second decision.
    for i in 0..60 {
        h.md.candle(i, px);
    }
    let got = quiet(&mut ev, QUIET).await;
    assert_eq!(
        signals(&got),
        0,
        "{:?}",
        got.iter().map(kind).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn several_missed_closes_only_the_latest_trades() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let last = tv_started(&mut h, &mut ev).await;
    // Frozen across 4 hourly closes (hours 0..3).
    let px = tv_more(&h, 0..4, last);
    wake(&h, T0 + 4 * 60 * MIN + 2 * MIN, px);
    let mut got = read_until(&mut ev, |e| kind(e) == "signal").await;
    got.extend(quiet(&mut ev, QUIET).await);
    let sigs: Vec<i64> = got
        .iter()
        .filter_map(|e| match &e.event {
            Some(Event::Signal(s)) => Some(s.ts_ms),
            _ => None,
        })
        .collect();
    assert_eq!(sigs, vec![T0 + 4 * 60 * MIN - 1], "only hour 3 decides");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconnect_without_a_gap_does_nothing() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let last = tv_started(&mut h, &mut ev).await;
    // A short outage inside hour 0: no close was missed.
    let px = tv_more(&h, 0..1, last);
    wake(&h, T0 + 10 * MIN, px);
    let got = quiet(&mut ev, QUIET).await;
    assert_eq!(
        signals(&got),
        0,
        "{:?}",
        got.iter().map(kind).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missed_close_waits_for_a_fresh_book() {
    let mut h = harness(false).await;
    let mut ev = events(&mut h.client, "", 0).await;
    let last = tv_started(&mut h, &mut ev).await;
    let px = tv_more(&h, 0..1, last);
    // Woke; the old book (event time T0) is still there and an hour old: no decision on it.
    let now = T0 + 65 * MIN;
    h.clock.set(now);
    h.md.disconnect();
    let got = quiet(&mut ev, QUIET).await;
    assert_eq!(signals(&got), 0);
    // A fresh book arrives: the missed close is decided once.
    h.md.depth_ts.store(now, Ordering::SeqCst);
    h.md.set_tob(px - dec!(0.01), px);
    let mut got = read_until(&mut ev, |e| kind(e) == "signal").await;
    got.extend(quiet(&mut ev, QUIET).await);
    assert_eq!(signals(&got), 1);
    assert!(got.iter().all(|e| is_rejected(e).is_none()));
}
