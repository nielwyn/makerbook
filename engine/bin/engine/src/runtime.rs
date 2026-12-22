//! Engine runtime: market feeds, paper and live executors, strategy tasks, kill switch.
//!
//! Live (MODE_LIVE, gate on, testnet credentials set): one [`LiveExecutor`] per symbol shared
//! by its strategies, a testnet [`MarketFeed`] per (symbol, interval), and one user-data-stream
//! task that feeds execution reports to the executors and reconciles them after every
//! (re)subscribe. The venue sits behind a [`SwitchableExchange`], so SetExchangeCredentials
//! takes effect on the next request.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use makerbook_domain::Exchange;
use makerbook_domain::{
    BookSnapshot, Candle, ClientOrderId, Decimal, EventPayload, ExchangeError, Fill, Interval,
    MarketData, MarketEvent, MarketStream, Mode, Order, Position, RiskLimits, Side, Signal,
    StrategyId, StrategyKind, StrategyState, StreamKind, Symbol, SymbolRules, TopOfBook, TsMs,
};
use makerbook_exec::{Clock, ExecError, ExecEvent, Executor, LiveExecutor, PaperExecutor};
use makerbook_market::{
    Backoff, MarketFeed, MarketFeedHandle, UserDataSource, UserStreamEvent, WsObserver,
};
use makerbook_risk::{
    strategy_view, KillSwitch, RejectCode, RiskCarry, RiskGuards, RiskInput, RiskManager, RiskSeed,
};
use makerbook_strategy::{below_min_notional, build_strategy, Strategy, StrategyContext};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tonic::Status;

use crate::config::EngineConfig;
use crate::convert::{self, exchange_status};
use crate::credentials::{default_factory, Credentials, ExchangeFactory, SwitchableExchange};
use crate::events::EventBus;
use crate::mainnet::{self, AtRiskBook};
use crate::metrics::EngineMetrics;
use crate::pb;

/// strategy_status message of the `stopping`/`stopped` the engine emits for each strategy it
/// stops on a graceful shutdown (SIGTERM, e.g. `docker restart`). Unlike an owner stop (no
/// message), the API auto-resumes these on the next engine run.
pub const SHUTDOWN_STOP_MESSAGE: &str = "engine shutting down";
/// Halt must finish within 1 s (C4 rule 6); we wait this long for cancels and stops.
const HALT_TIMEOUT: Duration = Duration::from_millis(900);
/// The live symbol the engine always watches once credentials are set (the project trades
/// BTC/USDT): its executor starts without a strategy, and the halt sweep always checks it.
const LIVE_DEFAULT_SYMBOL: &str = "BTCUSDT";
/// Prefix of every makerbook live/paper client order id (see `ClientOrderId::new_random`).
const MAKERBOOK_ID_PREFIX: &str = "mb";
/// How long StopStrategy waits for the strategy task.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// Live executors look back this far for own fills when no position timestamp is given.
const LIVE_LOOKBACK_MS: i64 = 24 * 60 * 60 * 1000;
/// Most klines one backfill request asks for (Binance limit).
const MAX_KLINES_PER_REQUEST: u16 = 1000;
/// Furthest back a requested 1m backfill reaches (days).
const MAX_BACKFILL_SINCE_DAYS: i64 = 30;
/// Most paginated klines requests of one backfill (30 days of 1m bars is 44 pages of 1000).
const MAX_BACKFILL_PAGES: usize = 50;
/// Live exchange rules and filters are re-read this often (checklist #1) ...
const RULES_REFRESH_EVERY: Duration = Duration::from_secs(3600);
/// ... checked at this cadence (earlier after a -1013 filter reject).
const RULES_CHECK_EVERY: Duration = Duration::from_secs(60);
/// Long timers (key re-check) wake this often to compare the wall clock too.
const TIMER_POLL_EVERY: Duration = Duration::from_secs(60);
/// Each running strategy checks this often (and on every market-data resync) whether a candle
/// close was missed, e.g. while the host was suspended.
const GAP_CHECK_EVERY: Duration = Duration::from_secs(30);
/// A close is missing (or a live candle late) once it is this far past its close time.
const GAP_GRACE_MS: i64 = 15_000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Publishes events stamped with the engine clock and counts them in the metrics.
#[derive(Clone)]
struct Emitter {
    bus: Arc<EventBus>,
    clock: Arc<dyn Clock>,
    metrics: EngineMetrics,
}

impl Emitter {
    fn emit(&self, payload: EventPayload) -> u64 {
        match &payload {
            EventPayload::OrderUpdate(o) => self.metrics.on_order(o),
            EventPayload::Fill(f) => self.metrics.on_fill(f),
            EventPayload::Halted { .. } => self.metrics.halted.set(1),
            EventPayload::Resumed { .. } => self.metrics.halted.set(0),
            _ => {}
        }
        let seq = self.bus.publish(self.clock.now_ms(), payload);
        self.metrics
            .event_seq
            .set(i64::try_from(seq).unwrap_or(i64::MAX));
        seq
    }

    fn status(&self, strategy_id: StrategyId, state: StrategyState, message: Option<String>) {
        self.emit(EventPayload::StrategyStatus {
            strategy_id,
            state,
            message,
        });
    }
}

/// Feed + executor for one (symbol, interval): paper, or the symbol's shared live executor.
pub(crate) struct Market {
    pub(crate) feed: MarketFeedHandle,
    pub(crate) exec: Arc<dyn Executor>,
    pub(crate) rules: SymbolRules,
}

/// The live venue, built from the current credentials on first live use.
struct LiveVenue {
    ex: Arc<SwitchableExchange>,
    /// Bumped on every credential change so the user stream resubscribes with the new keys.
    generation: watch::Sender<u64>,
    /// The user-data-stream task; stopped on shutdown/drop.
    user_stream: tokio::task::JoinHandle<()>,
}

type LiveExecs = Arc<Mutex<BTreeMap<Symbol, Arc<LiveExecutor>>>>;

/// Market, warmup data source and (live only) the account for balances.
type LaunchVenue = (Arc<Market>, Arc<dyn MarketData>, Option<Arc<dyn Exchange>>);

/// State a strategy task shares with GetStatus.
struct Shared {
    state: StrategyState,
    position: Position,
    open_orders: BTreeMap<ClientOrderId, Order>,
    /// Loss/drawdown state for the next start of this strategy in this engine process.
    risk_carry: Option<RiskCarry>,
}

struct StopCmd {
    cancel_open: bool,
    /// strategy_status message of the stop (None = an owner stop or the kill switch).
    message: Option<&'static str>,
    reply: oneshot::Sender<u32>,
}

struct StrategyEntry {
    kind: StrategyKind,
    symbol: Symbol,
    mode: Mode,
    shared: Arc<Mutex<Shared>>,
    control: Option<mpsc::Sender<StopCmd>>,
}

/// Armed while [`Engine::start_strategy`] awaits the launch. Dropped armed = the request was
/// canceled mid-launch (the launch spawns the strategy task last, with no await after it, so
/// no task runs): the slot becomes `error`, with an event, so the strategy can be started again.
struct StartGuard {
    id: StrategyId,
    shared: Arc<Mutex<Shared>>,
    em: Emitter,
    armed: bool,
}

impl Drop for StartGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut sh = lock(&self.shared);
        if sh.state == StrategyState::Starting {
            sh.state = StrategyState::Error;
            drop(sh);
            tracing::warn!(strategy_id = %self.id, "start canceled before it finished");
            self.em.status(
                self.id,
                StrategyState::Error,
                Some("start canceled before it finished (caller deadline); start it again".into()),
            );
        }
    }
}

/// The engine: owns every runtime component. Use through `Arc<Engine>`.
pub struct Engine {
    pub(crate) config: EngineConfig,
    pub(crate) md: Arc<dyn MarketData>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) bus: Arc<EventBus>,
    kill: KillSwitch,
    started_ms: TsMs,
    markets: tokio::sync::Mutex<BTreeMap<(Symbol, Interval), Arc<Market>>>,
    live_markets: tokio::sync::Mutex<BTreeMap<(Symbol, Interval), Arc<Market>>>,
    live: tokio::sync::Mutex<Option<LiveVenue>>,
    live_execs: LiveExecs,
    /// Serialises creating a symbol's live executor (strategy launch vs. credential warm-up).
    live_exec_init: tokio::sync::Mutex<()>,
    factory: ExchangeFactory,
    executors: Mutex<Vec<Arc<dyn Executor>>>,
    rules: tokio::sync::Mutex<BTreeMap<Symbol, SymbolRules>>,
    strategies: Mutex<BTreeMap<StrategyId, StrategyEntry>>,
    halt_lock: tokio::sync::Mutex<()>,
    pub(crate) credentials: Credentials,
    /// Mainnet: result of the last API-key permission check (Err = not verified / unsafe;
    /// live mainnet trading is refused until Ok).
    key_status: Mutex<Result<(), String>>,
    /// Mainnet: the hourly key re-check task (spawned on the first verified key).
    key_recheck: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Mainnet: quote at risk per live strategy (the cap is across all of them).
    at_risk: Arc<AtRiskBook>,
    metrics: EngineMetrics,
    /// Set once on shutdown: every open StreamMarket / StreamEvents ends with UNAVAILABLE.
    closing: watch::Sender<bool>,
    open_market_streams: Arc<AtomicUsize>,
    open_event_streams: Arc<AtomicUsize>,
    /// [`GAP_CHECK_EVERY`]; shorter in unit tests.
    gap_check_every: Mutex<Duration>,
}

/// Counts one open server stream while alive.
pub(crate) struct StreamGuard(Arc<AtomicUsize>);

impl StreamGuard {
    fn new(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(counter))
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Engine {
    /// Builds the engine (no feeds are started until first use). Live trading uses the
    /// Binance spot testnet ([`default_factory`]).
    pub fn new(config: EngineConfig, md: Arc<dyn MarketData>, clock: Arc<dyn Clock>) -> Arc<Self> {
        let venue = config.venue;
        Self::new_with(config, md, clock, default_factory(venue))
    }

    /// Like [`Engine::new`] with an injectable live venue factory (test hook: pass a factory
    /// returning a scripted fake [`crate::LiveExchange`]). The factory is called with the
    /// current credentials on first live use and again after every SetExchangeCredentials.
    pub fn new_with(
        config: EngineConfig,
        md: Arc<dyn MarketData>,
        clock: Arc<dyn Clock>,
        factory: ExchangeFactory,
    ) -> Arc<Self> {
        Self::new_with_metrics(config, md, clock, factory, EngineMetrics::new())
    }

    /// Like [`Engine::new_with`], recording into `metrics` (main shares them with the market
    /// data WebSocket observer and the `/metrics` listener).
    pub fn new_with_metrics(
        config: EngineConfig,
        md: Arc<dyn MarketData>,
        clock: Arc<dyn Clock>,
        factory: ExchangeFactory,
        metrics: EngineMetrics,
    ) -> Arc<Self> {
        let bus = Arc::new(EventBus::new(config.event_buffer));
        let started_ms = clock.now_ms();
        Arc::new(Self {
            config,
            md,
            clock,
            bus,
            kill: KillSwitch::new(),
            started_ms,
            markets: tokio::sync::Mutex::new(BTreeMap::new()),
            live_markets: tokio::sync::Mutex::new(BTreeMap::new()),
            live: tokio::sync::Mutex::new(None),
            live_execs: Arc::default(),
            live_exec_init: tokio::sync::Mutex::new(()),
            factory,
            executors: Mutex::new(Vec::new()),
            rules: tokio::sync::Mutex::new(BTreeMap::new()),
            strategies: Mutex::new(BTreeMap::new()),
            halt_lock: tokio::sync::Mutex::new(()),
            credentials: Credentials::new(),
            key_status: Mutex::new(Err("no API key verified yet".into())),
            key_recheck: Mutex::new(None),
            at_risk: Arc::new(AtRiskBook::new()),
            metrics,
            closing: watch::channel(false).0,
            open_market_streams: Arc::default(),
            open_event_streams: Arc::default(),
            gap_check_every: Mutex::new(GAP_CHECK_EVERY),
        })
    }

    /// The engine's metrics.
    pub fn metrics(&self) -> &EngineMetrics {
        &self.metrics
    }

    /// The gRPC service for this engine.
    pub fn service(
        self: &Arc<Self>,
    ) -> pb::engine_service_server::EngineServiceServer<crate::server::EngineGrpc> {
        pb::engine_service_server::EngineServiceServer::new(crate::server::EngineGrpc::new(
            Arc::clone(self),
        ))
    }

    fn emitter(&self) -> Emitter {
        Emitter {
            bus: Arc::clone(&self.bus),
            clock: Arc::clone(&self.clock),
            metrics: self.metrics.clone(),
        }
    }

    /// Whether the kill switch is engaged.
    pub fn is_halted(&self) -> bool {
        self.kill.is_halted()
    }

    /// Exchange rules for `symbol`, cached after the first successful fetch.
    pub(crate) async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, Status> {
        let mut cache = self.rules.lock().await;
        if let Some(r) = cache.get(symbol) {
            return Ok(r.clone());
        }
        let r = self
            .md
            .symbol_rules(symbol)
            .await
            .map_err(|e| exchange_status("symbol rules", &e))?;
        cache.insert(symbol.clone(), r.clone());
        Ok(r)
    }

    /// Feed + executor for (symbol, interval); started on first use, kept until exit.
    pub(crate) async fn market(
        &self,
        symbol: &Symbol,
        interval: Interval,
    ) -> Result<Arc<Market>, Status> {
        let mut markets = self.markets.lock().await;
        if let Some(m) = markets.get(&(symbol.clone(), interval)) {
            return Ok(Arc::clone(m));
        }
        let rules = self.symbol_rules(symbol).await?;
        let md: Arc<dyn MarketData> = Arc::new(StampedMarketData::new(
            Arc::clone(&self.md),
            "public",
            self.metrics.clone(),
            Arc::clone(&self.clock),
        ));
        let feed = MarketFeed::start(md, symbol.clone(), interval)
            .await
            .map_err(|e| Status::unavailable(format!("market feed for {symbol}: {e}")))?;
        let exec = PaperExecutor::start(
            rules.clone(),
            self.config.fees.clone(),
            feed.top_of_book(),
            feed.subscribe_trades(),
            self.kill.clone(),
            Arc::clone(&self.clock),
        );
        let exec: Arc<dyn Executor> = exec;
        lock(&self.executors).push(Arc::clone(&exec));
        let m = Arc::new(Market { feed, exec, rules });
        markets.insert((symbol.clone(), interval), Arc::clone(&m));
        tracing::info!(%symbol, interval = interval.as_str(), "market started");
        Ok(m)
    }

    /// SetExchangeCredentials: validates and stores; a running live venue is rebuilt with the
    /// new keys and the user stream resubscribes.
    ///
    /// Mainnet: the new key's permissions are checked first ([`mainnet::check_key`]); an unsafe
    /// or unverifiable key is refused (FAILED_PRECONDITION with the reason) and not stored.
    pub(crate) async fn set_credentials(
        self: &Arc<Self>,
        req: &pb::SetExchangeCredentialsRequest,
    ) -> Result<(), Status> {
        let parsed = Credentials::parse_pb(req)?;
        if self.config.venue.is_mainnet() {
            let ex = (self.factory)(&parsed.to_testnet())
                .map_err(|e| Status::failed_precondition(format!("mainnet client: {e}")))?;
            if let Err(reason) = mainnet::check_key(ex.as_ref()).await {
                tracing::warn!(%reason, "mainnet API key refused");
                *lock(&self.key_status) = Err(reason.clone());
                return Err(Status::failed_precondition(reason));
            }
            *lock(&self.key_status) = Ok(());
            tracing::info!("mainnet API key verified: spot trading only, IP-restricted");
            self.spawn_key_recheck();
        }
        self.credentials.set(parsed);
        let live = self.live.lock().await;
        if let (Some(v), Some(creds)) = (live.as_ref(), self.credentials.get()) {
            let ex = (self.factory)(&creds.to_testnet())
                .map_err(|e| Status::failed_precondition(format!("testnet client: {e}")))?;
            v.ex.replace(ex);
            v.generation.send_modify(|g| *g += 1);
            tracing::info!("live venue switched to new credentials");
        }
        Ok(())
    }

    /// Mainnet: Ok only after a successful key check. Testnet: always Ok.
    fn mainnet_key_ok(&self) -> Result<(), Status> {
        if !self.config.venue.is_mainnet() {
            return Ok(());
        }
        lock(&self.key_status).clone().map_err(|reason| {
            Status::failed_precondition(format!("mainnet API key not verified: {reason}"))
        })
    }

    /// Mainnet: re-checks the current key's permissions (the hourly task calls this). On
    /// failure live mainnet trading is refused and the engine halts (cancels orders, stops
    /// strategies, emits `halted` → API alert). Returns the check result.
    pub async fn recheck_mainnet_key(&self) -> Result<(), String> {
        if !self.config.venue.is_mainnet() {
            return Ok(());
        }
        let Some(creds) = self.credentials.get() else {
            return Ok(());
        };
        let res = match (self.factory)(&creds.to_testnet()) {
            Ok(ex) => mainnet::check_key(ex.as_ref()).await,
            Err(e) => Err(format!("mainnet client: {e}")),
        };
        *lock(&self.key_status) = res.clone();
        if let Err(reason) = &res {
            tracing::error!(%reason, "mainnet API key re-check failed; halting");
            self.halt(&format!("mainnet key check failed: {reason}"))
                .await;
        }
        res
    }

    fn spawn_key_recheck(self: &Arc<Self>) {
        let mut slot = lock(&self.key_recheck);
        if slot.is_some() {
            return;
        }
        let weak = Arc::downgrade(self);
        let clock = Arc::clone(&self.clock);
        *slot = Some(tokio::spawn(async move {
            loop {
                // Due by either clock: a suspend stops the monotonic one, not the wall clock.
                let (at, wall) = (Instant::now(), clock.now_ms());
                while elapsed_either(at, wall, clock.now_ms()) < mainnet::KEY_RECHECK_EVERY {
                    tokio::time::sleep(TIMER_POLL_EVERY.min(mainnet::KEY_RECHECK_EVERY)).await;
                }
                let Some(engine) = weak.upgrade() else {
                    return;
                };
                let _ = engine.recheck_mainnet_key().await;
            }
        }));
    }

    /// The live venue; built (and its user stream started) on first use.
    async fn live_venue(&self) -> Result<Arc<SwitchableExchange>, Status> {
        self.mainnet_key_ok()?;
        let mut live = self.live.lock().await;
        if let Some(v) = live.as_ref() {
            return Ok(Arc::clone(&v.ex));
        }
        let creds = self
            .credentials
            .get()
            .ok_or_else(|| Status::failed_precondition("no testnet credentials"))?;
        let ex = (self.factory)(&creds.to_testnet())
            .map_err(|e| Status::failed_precondition(format!("testnet client: {e}")))?;
        let ex = Arc::new(SwitchableExchange::new(ex));
        let (generation, gen_rx) = watch::channel(0u64);
        let user_stream = tokio::spawn(user_stream_task(
            Arc::clone(&ex),
            Arc::clone(&self.live_execs),
            gen_rx,
        ));
        *live = Some(LiveVenue {
            ex: Arc::clone(&ex),
            generation,
            user_stream,
        });
        tracing::info!(venue = self.config.venue.as_str(), "live venue ready");
        Ok(ex)
    }

    /// Testnet feed + the symbol's shared live executor; started on first use.
    async fn live_market(
        &self,
        symbol: &Symbol,
        interval: Interval,
        since_ms: TsMs,
    ) -> Result<Arc<Market>, Status> {
        let venue = self.live_venue().await?;
        let mut markets = self.live_markets.lock().await;
        if let Some(m) = markets.get(&(symbol.clone(), interval)) {
            return Ok(Arc::clone(m));
        }
        let rules = venue
            .symbol_rules(symbol)
            .await
            .map_err(|e| exchange_status("testnet symbol rules", &e))?;
        let exec = self.live_exec(&venue, symbol, &rules, since_ms).await?;
        // The testnet feed reports lag and reconnects like the public one (F8).
        let md: Arc<dyn MarketData> = Arc::new(ObservedMarketData::new(
            venue,
            Arc::new(self.metrics.clone()),
            Arc::clone(&self.clock),
        ));
        let md: Arc<dyn MarketData> = Arc::new(StampedMarketData::new(
            md,
            "testnet",
            self.metrics.clone(),
            Arc::clone(&self.clock),
        ));
        let feed = MarketFeed::start(md, symbol.clone(), interval)
            .await
            .map_err(|e| Status::unavailable(format!("testnet market feed for {symbol}: {e}")))?;
        if let Some(live) = lock(&self.live_execs).get(symbol) {
            live.set_reference(feed.top_of_book());
        }
        let m = Arc::new(Market { feed, exec, rules });
        markets.insert((symbol.clone(), interval), Arc::clone(&m));
        tracing::info!(%symbol, interval = interval.as_str(), "live market started");
        Ok(m)
    }

    /// The symbol's shared live executor; started on first use (reconciling fills since
    /// `since_ms`), together with its unowned-order forwarder (C4 §4).
    async fn live_exec(
        &self,
        venue: &Arc<SwitchableExchange>,
        symbol: &Symbol,
        rules: &SymbolRules,
        since_ms: TsMs,
    ) -> Result<Arc<LiveExecutor>, Status> {
        let _init = self.live_exec_init.lock().await;
        if let Some(e) = lock(&self.live_execs).get(symbol).cloned() {
            return Ok(e);
        }
        let ex: Arc<dyn Exchange> = venue.clone();
        let e = LiveExecutor::start(
            ex,
            symbol.clone(),
            rules.clone(),
            self.kill.clone(),
            Arc::clone(&self.clock),
            since_ms,
        )
        .await
        .map_err(|e| match e {
            ExecError::Exchange(x) => exchange_status("live executor", &x),
            other => Status::internal(format!("live executor: {other}")),
        })?;
        refresh_live_rules(&e, venue, false).await;
        lock(&self.live_execs).insert(symbol.clone(), Arc::clone(&e));
        let dyn_exec: Arc<dyn Executor> = e.clone();
        lock(&self.executors).push(dyn_exec);
        tokio::spawn(forward_unowned(Arc::clone(&e), self.emitter()));
        tokio::spawn(keep_live_rules_fresh(
            Arc::downgrade(&e),
            Arc::clone(venue),
            Arc::clone(&self.clock),
        ));
        tracing::info!(%symbol, "live executor started");
        Ok(e)
    }

    /// Live only, once credentials are set: starts the default symbol's live executor without
    /// a strategy, so makerbook orders left by an earlier engine run are watched and their
    /// updates and fills recorded (C4 §4). Also makes the next live start fast. No-op when live
    /// is disabled, credentials are missing, or the executor already runs.
    pub async fn warm_live(&self) -> Result<(), Status> {
        if !self.config.live_enabled || self.credentials.get().is_none() {
            return Ok(());
        }
        let symbol = Symbol::parse(LIVE_DEFAULT_SYMBOL)
            .map_err(|e| Status::internal(format!("default symbol: {e}")))?;
        if lock(&self.live_execs).contains_key(&symbol) {
            return Ok(());
        }
        let venue = self.live_venue().await?;
        let rules = venue
            .symbol_rules(&symbol)
            .await
            .map_err(|e| exchange_status("testnet symbol rules", &e))?;
        let since = self.clock.now_ms() - LIVE_LOOKBACK_MS;
        self.live_exec(&venue, &symbol, &rules, since).await?;
        Ok(())
    }

    /// StartStrategy (see step 07 flow).
    pub(crate) async fn start_strategy(
        &self,
        req: pb::StartStrategyRequest,
    ) -> Result<StrategyState, Status> {
        if self.kill.is_halted() {
            return Err(Status::failed_precondition("engine is halted"));
        }
        let id = convert::strategy_id_from_pb("strategy_id", &req.strategy_id)?;
        if self.is_running(id) {
            return Err(Status::already_exists(format!(
                "strategy {id} is already running"
            )));
        }
        // ---- validate
        let kind = convert::strategy_kind_from_pb(req.kind)?;
        let symbol = convert::symbol_from_pb("symbol", &req.symbol)?;
        let interval = convert::interval_from_pb(req.interval)?;
        let mode = convert::mode_from_pb(req.mode)?;
        let strategy = build_strategy(id, kind, symbol.clone(), interval, &req.params_json)
            .map_err(|e| Status::invalid_argument(format!("invalid params_json: {e}")))?;
        let limits = convert::risk_limits_from_pb(
            req.risk_limits
                .as_ref()
                .ok_or_else(|| Status::invalid_argument("risk_limits is required"))?,
        )?;
        let quote_balance =
            convert::decimal_from_pb("initial_quote_balance", &req.initial_quote_balance)?;
        if quote_balance < Decimal::ZERO {
            return Err(Status::invalid_argument(
                "initial_quote_balance must be >= 0",
            ));
        }
        // Restart-safe risk state from the API's DB (approved 2026-12-20).
        let seed_field = |name: &str, v: &Option<String>| -> Result<Option<Decimal>, Status> {
            match v {
                None => Ok(None),
                Some(s) => {
                    let d = convert::decimal_from_pb(name, s)?;
                    if d < Decimal::ZERO {
                        return Err(Status::invalid_argument(format!("{name} must be >= 0")));
                    }
                    Ok(Some(d))
                }
            }
        };
        let risk_seed = RiskSeed {
            day_start_equity: seed_field("day_start_equity", &req.day_start_equity)?,
            peak_equity: seed_field("peak_equity", &req.peak_equity)?,
        };
        let now = self.clock.now_ms();
        let position = match &req.initial_position {
            Some(p) => {
                let p = convert::position_from_pb(p)?;
                if p.strategy_id != id || p.symbol != symbol {
                    return Err(Status::invalid_argument(
                        "initial_position must match strategy_id and symbol",
                    ));
                }
                p
            }
            None => Position::flat(id, symbol.clone(), now),
        };
        // Live executors fetch own fills since the position's timestamp, else the last 24 h.
        let since_ms = match &req.initial_position {
            Some(_) => position.updated_ms,
            None => now - LIVE_LOOKBACK_MS,
        };
        // Fills at or before the restored position's last fill are already in it; a replay of
        // them (claimed orders, C4 §4) must not be applied twice.
        let settled_through_ms = req.initial_position.as_ref().map(|_| position.updated_ms);
        // MODE_LIVE: DB-open orders of this strategy, owned again after a restart. Paper ignores.
        let owned_ids = if mode == Mode::Live {
            req.owned_client_order_ids
                .iter()
                .map(|s| {
                    ClientOrderId::parse(s).map_err(|_| {
                        Status::invalid_argument(format!(
                            "invalid owned_client_order_ids entry: {s:?}"
                        ))
                    })
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        match mode {
            Mode::Paper => {}
            Mode::Live if !self.config.live_enabled => {
                return Err(Status::failed_precondition(
                    "live mode is disabled (needs --live and MAKERBOOK_LIVE_ENABLED=true)",
                ))
            }
            Mode::Live => {
                if self.credentials.get().is_none() {
                    return Err(Status::failed_precondition("no testnet credentials"));
                }
                if self.config.venue.is_mainnet() {
                    // Kind/symbol/balance here; "one live strategy" again under the slot lock.
                    mainnet::check_start(
                        kind,
                        &symbol,
                        quote_balance,
                        self.config.mainnet_max_at_risk_quote,
                        false,
                    )?;
                    self.mainnet_key_ok()?;
                }
            }
            Mode::Backtest => {
                return Err(Status::invalid_argument(
                    "MODE_BACKTEST is not valid for StartStrategy; use RunBacktest",
                ))
            }
        }

        // ---- reserve the slot
        let shared = Arc::new(Mutex::new(Shared {
            state: StrategyState::Starting,
            position: position.clone(),
            open_orders: BTreeMap::new(),
            risk_carry: None,
        }));
        let risk_carry;
        {
            let mut map = lock(&self.strategies);
            if map
                .get(&id)
                .is_some_and(|e| is_active(lock(&e.shared).state))
            {
                return Err(Status::already_exists(format!(
                    "strategy {id} is already running"
                )));
            }
            if mode == Mode::Live && self.config.venue.is_mainnet() {
                let other_live = map.iter().any(|(k, e)| {
                    *k != id && e.mode == Mode::Live && is_active(lock(&e.shared).state)
                });
                mainnet::check_start(
                    kind,
                    &symbol,
                    quote_balance,
                    self.config.mainnet_max_at_risk_quote,
                    other_live,
                )?;
            }
            // A restart (same engine process) continues today's loss and the drawdown peak.
            risk_carry = map.get(&id).and_then(|e| lock(&e.shared).risk_carry);
            lock(&shared).risk_carry = risk_carry;
            map.insert(
                id,
                StrategyEntry {
                    kind,
                    symbol: symbol.clone(),
                    mode,
                    shared: Arc::clone(&shared),
                    control: None,
                },
            );
        }
        let em = self.emitter();
        em.status(id, StrategyState::Starting, None);
        // If the caller goes away mid-launch (gRPC deadline/cancel drops this future), the
        // strategy must not stay `starting` forever: the guard marks it `error`.
        let mut guard = StartGuard {
            id,
            shared: Arc::clone(&shared),
            em: self.emitter(),
            armed: true,
        };

        let launched = self
            .launch(
                id,
                mode,
                since_ms,
                settled_through_ms,
                owned_ids,
                strategy,
                limits,
                risk_carry,
                risk_seed,
                position,
                quote_balance,
                &shared,
            )
            .await;
        guard.armed = false;
        match launched {
            Ok(control) => {
                if let Some(e) = lock(&self.strategies).get_mut(&id) {
                    e.control = Some(control);
                }
                tracing::info!(strategy_id = %id, kind = kind.as_str(), %symbol, "strategy running");
                Ok(StrategyState::Running)
            }
            Err((state, status)) => {
                lock(&shared).state = state;
                let msg = status.message().to_string();
                em.status(id, state, Some(msg));
                Err(status)
            }
        }
    }

    /// Market, warmup, risk manager and task spawn. On error returns the final state to set.
    #[allow(clippy::too_many_arguments)]
    async fn launch(
        &self,
        id: StrategyId,
        mode: Mode,
        since_ms: TsMs,
        settled_through_ms: Option<TsMs>,
        owned_ids: Vec<ClientOrderId>,
        mut strategy: Box<dyn Strategy>,
        limits: RiskLimits,
        risk_carry: Option<RiskCarry>,
        risk_seed: RiskSeed,
        position: Position,
        quote_balance: Decimal,
        shared: &Arc<Mutex<Shared>>,
    ) -> Result<mpsc::Sender<StopCmd>, (StrategyState, Status)> {
        let symbol = strategy.symbol().clone();
        let interval = strategy.interval();
        let fail = |s: Status| (StrategyState::Error, s);
        let (market, md, account): LaunchVenue = if mode == Mode::Live {
            let m = self
                .live_market(&symbol, interval, since_ms)
                .await
                .map_err(fail)?;
            let venue = self.live_venue().await.map_err(fail)?;
            let md: Arc<dyn MarketData> = venue.clone();
            let account: Arc<dyn Exchange> = venue;
            (m, md, Some(account))
        } else {
            let m = self.market(&symbol, interval).await.map_err(fail)?;
            (m, Arc::clone(&self.md), None)
        };
        // Subscribe before warmup so no live candle or exec event is missed.
        let candles = market.feed.subscribe_candles();
        let exec_rx = market.exec.subscribe();
        // Live: claim this strategy's orders from before a restart (replayed into exec_rx),
        // reconcile them, and start from the strategy's open orders the executor knows.
        let mut owned: BTreeSet<ClientOrderId> = BTreeSet::new();
        let mut open: BTreeMap<ClientOrderId, Order> = BTreeMap::new();
        if mode == Mode::Live {
            let live = lock(&self.live_execs).get(&symbol).cloned();
            if let Some(live) = live {
                if !owned_ids.is_empty() {
                    owned.extend(owned_ids.iter().cloned());
                    live.set_owned(id, owned_ids);
                    live.reconcile().await.map_err(|e| {
                        fail(match e {
                            ExecError::Exchange(x) => exchange_status("live reconcile", &x),
                            other => Status::internal(format!("live reconcile: {other}")),
                        })
                    })?;
                }
                let mine = live.open_orders().await.unwrap_or_default();
                for o in mine.into_iter().filter(|o| o.strategy_id == Some(id)) {
                    owned.insert(o.client_order_id.clone());
                    open.insert(o.client_order_id.clone(), o);
                }
            }
        }

        let mut last_close = None;
        let mut catch_up = None;
        // Close time of the newest candle the task has seen (gap detection, dedupe): the
        // warm-up's newest close, else the last window that closed before the start.
        let mut last_close_ms = interval.align(self.clock.now_ms()).saturating_sub(1);
        let warmup = strategy.warmup_candles();
        if warmup > 0 {
            let now = self.clock.now_ms();
            let n = warmup.saturating_add(1);
            let span = interval
                .duration_ms()
                .saturating_mul(i64::try_from(n).unwrap_or(i64::MAX));
            let limit = u16::try_from(n).unwrap_or(u16::MAX);
            let hist = md
                .klines(&symbol, interval, now.saturating_sub(span), now, limit)
                .await
                .map_err(|e| fail(exchange_status("warmup klines", &e)))?;
            let mut closed: Vec<&Candle> = hist.iter().filter(|c| c.closed).collect();
            if let Some(latest) = closed.last() {
                last_close_ms = latest.close_time_ms;
            }
            // trend_vol catch-up: the latest close is decided like a live close once the task
            // runs (a daily close missed while the engine was off still trades, once).
            if strategy.kind() == StrategyKind::TrendVol {
                if let Some(latest) = closed.last() {
                    let age = now.saturating_sub(latest.close_time_ms);
                    if age <= catch_up_max_age_ms(interval) {
                        catch_up = closed.pop().cloned();
                    } else {
                        tracing::info!(strategy_id = %id, age_ms = age, "trend_vol catch-up skipped: latest close is older than 2 intervals; waiting for the next close");
                    }
                }
            }
            for c in closed {
                let ctx = StrategyContext {
                    position: &position,
                    quote_balance,
                    top_of_book: None,
                    open_orders: 0,
                };
                let _ = strategy.on_candle(c, &ctx);
                last_close = Some(c.close);
            }
        }
        let mark = last_close.unwrap_or(position.avg_entry_price);
        let equity = quote_balance + position.qty * mark;
        let risk_now = self.clock.now_ms();
        let mut risk = RiskManager::new(
            limits,
            self.config.fees.clone(),
            self.kill.clone(),
            equity,
            risk_now,
        )
        .map_err(|e| fail(Status::invalid_argument(e.to_string())))?
        // Same guards as backtests (backtest_svc.rs).
        .with_guards(RiskGuards::default());
        // Same engine process: the in-memory carry is exact. After an engine restart: the
        // API's DB-derived seed.
        match &risk_carry {
            Some(c) => risk.restore(c, risk_now),
            None => risk.seed(&risk_seed),
        }
        if let Some(close) = last_close {
            risk.on_close(close);
        }

        if self.kill.is_halted() {
            return Err((
                StrategyState::Stopped,
                Status::failed_precondition("engine is halted"),
            ));
        }
        let (control_tx, control_rx) = mpsc::channel(4);
        let em = self.emitter();
        lock(shared).state = StrategyState::Running;
        self.metrics.strategies_running.inc();
        em.status(id, StrategyState::Running, None);
        let live_exec = if mode == Mode::Live {
            lock(&self.live_execs).get(&symbol).cloned()
        } else {
            None
        };
        let task = StrategyTask {
            id,
            symbol,
            strategy,
            risk,
            position,
            quote_balance,
            open,
            owned,
            pending_fills: BTreeMap::new(),
            settled_through_ms: if mode == Mode::Live {
                settled_through_ms
            } else {
                None
            },
            exec: Arc::clone(&market.exec),
            mode,
            account,
            rules: market.rules.clone(),
            live_exec,
            tob: market.feed.top_of_book(),
            em,
            shared: Arc::clone(shared),
            max_tob_age_ms: self.config.max_tob_age_ms,
            order_ttl_candles: self.config.order_ttl_candles,
            mainnet_cap: (mode == Mode::Live && self.config.venue.is_mainnet()).then(|| {
                (
                    self.config.mainnet_max_at_risk_quote,
                    Arc::clone(&self.at_risk),
                )
            }),
            mark,
            catch_up,
            md,
            resync: market.feed.resyncs(),
            last_close_ms,
            last_resync_ms: None,
            gap_check_every: *lock(&self.gap_check_every),
        };
        // Count a restored position and open buys before the first candle.
        task.sync_shared();
        tokio::spawn(task.run(control_rx, candles, exec_rx));
        Ok(control_tx)
    }

    fn is_running(&self, id: StrategyId) -> bool {
        lock(&self.strategies)
            .get(&id)
            .is_some_and(|e| is_active(lock(&e.shared).state))
    }

    /// StopStrategy: returns (final state, canceled orders).
    pub(crate) async fn stop_strategy(
        &self,
        id: StrategyId,
        cancel_open: bool,
    ) -> Result<(StrategyState, u32), Status> {
        let (control, shared) = {
            let map = lock(&self.strategies);
            let e = map
                .get(&id)
                .ok_or_else(|| Status::not_found(format!("unknown strategy {id}")))?;
            (e.control.clone(), Arc::clone(&e.shared))
        };
        let state = lock(&shared).state;
        match state {
            StrategyState::Stopped => return Ok((StrategyState::Stopped, 0)),
            StrategyState::Error => {
                lock(&shared).state = StrategyState::Stopped;
                self.emitter().status(id, StrategyState::Stopped, None);
                return Ok((StrategyState::Stopped, 0));
            }
            _ => {}
        }
        let Some(control) = control else {
            return Err(Status::failed_precondition(format!(
                "strategy {id} is still starting"
            )));
        };
        let canceled = send_stop(&control, cancel_open, None)
            .await
            .ok_or_else(|| Status::internal("strategy task did not stop"))?;
        let state = lock(&shared).state;
        Ok((state, canceled))
    }

    /// Kill switch: halt, cancel every open order, stop every strategy, emit one `halted`.
    /// Returns (canceled_orders, stopped_strategies). Idempotent (no-op when halted).
    pub async fn halt(&self, reason: &str) -> (u32, u32) {
        let _guard = self.halt_lock.lock().await;
        if self.kill.is_halted() {
            return (0, 0);
        }
        self.kill.halt();
        let controls: Vec<mpsc::Sender<StopCmd>> = lock(&self.strategies)
            .values()
            .filter(|e| is_active(lock(&e.shared).state))
            .filter_map(|e| e.control.clone())
            .collect();
        let execs: Vec<Arc<dyn Executor>> = lock(&self.executors).clone();
        let canceled = Arc::new(AtomicU32::new(0));
        let stopped = Arc::new(AtomicU32::new(0));
        let stops = controls.iter().map(|c| {
            let (canceled, stopped) = (Arc::clone(&canceled), Arc::clone(&stopped));
            async move {
                if let Some(n) = send_stop(c, true, None).await {
                    canceled.fetch_add(n, Ordering::SeqCst);
                    stopped.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        let cancels = execs.iter().map(|e| {
            let canceled = Arc::clone(&canceled);
            async move {
                match e.cancel_all().await {
                    Ok(v) => {
                        let n = u32::try_from(v.len()).unwrap_or(u32::MAX);
                        canceled.fetch_add(n, Ordering::SeqCst);
                    }
                    Err(err) => tracing::warn!(error = %err, "cancel_all failed during halt"),
                }
            }
        });
        // Orders every running live executor already tracks; the sweep leaves those to them.
        let tracked: BTreeSet<ClientOrderId> = {
            let live: Vec<Arc<LiveExecutor>> = lock(&self.live_execs).values().cloned().collect();
            let mut ids = BTreeSet::new();
            for e in live {
                for o in e.open_orders().await.unwrap_or_default() {
                    ids.insert(o.client_order_id);
                }
            }
            ids
        };
        let sweep = {
            let canceled = Arc::clone(&canceled);
            async move {
                let n = self.sweep_untracked_live_orders(&tracked).await;
                canceled.fetch_add(n, Ordering::SeqCst);
            }
        };
        let work = futures_util::future::join3(
            futures_util::future::join_all(stops),
            futures_util::future::join_all(cancels),
            sweep,
        );
        if tokio::time::timeout(HALT_TIMEOUT, work).await.is_err() {
            tracing::warn!("halt: not every cancel/stop finished within 900 ms");
        }
        let canceled = canceled.load(Ordering::SeqCst);
        let stopped = stopped.load(Ordering::SeqCst);
        self.emitter().emit(EventPayload::Halted {
            reason: reason.to_string(),
            canceled_orders: canceled,
        });
        tracing::warn!(reason, canceled, stopped, "engine halted");
        (canceled, stopped)
    }

    /// Halt sweep (C4 §6 "cancel all open orders"): cancels makerbook live orders that are
    /// open on the testnet but tracked by no running executor, e.g. orders left by a previous
    /// engine run whose strategies were never restarted. Only ids with the makerbook prefix
    /// ("mb") are touched; other orders on the account are left alone. Each cancel is emitted
    /// as an order_update so the API's records follow. Returns the number canceled.
    /// No-op unless live trading is enabled and credentials are set.
    async fn sweep_untracked_live_orders(&self, tracked: &BTreeSet<ClientOrderId>) -> u32 {
        if !self.config.live_enabled {
            return 0;
        }
        let existing = self.live.lock().await.as_ref().map(|v| Arc::clone(&v.ex));
        let ex: Arc<dyn Exchange> = match existing {
            Some(ex) => ex,
            None => {
                let Some(creds) = self.credentials.get() else {
                    return 0;
                };
                match (self.factory)(&creds.to_testnet()) {
                    Ok(ex) => {
                        let ex: Arc<dyn Exchange> = Arc::new(SwitchableExchange::new(ex));
                        ex
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "halt sweep: no testnet client");
                        return 0;
                    }
                }
            }
        };
        let mut symbols: BTreeSet<Symbol> = lock(&self.live_execs).keys().cloned().collect();
        if let Ok(s) = Symbol::parse(LIVE_DEFAULT_SYMBOL) {
            symbols.insert(s);
        }
        let mut orphans = Vec::new();
        for symbol in &symbols {
            match ex.open_orders(symbol).await {
                Ok(v) => orphans.extend(v.into_iter().filter(|o| {
                    is_makerbook_id(&o.client_order_id) && !tracked.contains(&o.client_order_id)
                })),
                Err(e) => tracing::warn!(%symbol, error = %e, "halt sweep: open orders failed"),
            }
        }
        let cancels = orphans.iter().map(|o| {
            let ex = Arc::clone(&ex);
            async move { ex.cancel_order(&o.symbol, &o.client_order_id).await }
        });
        let mut n = 0u32;
        for (o, r) in orphans
            .iter()
            .zip(futures_util::future::join_all(cancels).await)
        {
            match r {
                Ok(mut c) => {
                    n = n.saturating_add(1);
                    c.mode = Mode::Live;
                    tracing::warn!(
                        client_order_id = c.client_order_id.as_str(),
                        "halt sweep: canceled untracked live order"
                    );
                    self.emitter().emit(EventPayload::OrderUpdate(c));
                }
                Err(e) => tracing::warn!(
                    client_order_id = o.client_order_id.as_str(),
                    error = %e,
                    "halt sweep: cancel failed"
                ),
            }
        }
        n
    }

    /// Process shutdown (SIGTERM): stops every strategy and the live background tasks (user
    /// stream, periodic reconciles). Live orders stay on the exchange, to be owned again after
    /// the restart; paper orders, which die with the process, are canceled. Only [`Engine::halt`]
    /// cancels live orders.
    pub async fn shutdown(&self) {
        let controls: Vec<(Mode, mpsc::Sender<StopCmd>)> = lock(&self.strategies)
            .values()
            .filter(|e| is_active(lock(&e.shared).state))
            .filter_map(|e| e.control.clone().map(|c| (e.mode, c)))
            .collect();
        let stops = controls
            .iter()
            .map(|(mode, c)| send_stop(c, *mode != Mode::Live, Some(SHUTDOWN_STOP_MESSAGE)));
        if tokio::time::timeout(STOP_TIMEOUT, futures_util::future::join_all(stops))
            .await
            .is_err()
        {
            tracing::warn!("shutdown: not every strategy stopped in time");
        }
        if let Some(v) = self.live.lock().await.as_ref() {
            v.user_stream.abort();
        }
        let execs: Vec<Arc<LiveExecutor>> = lock(&self.live_execs).values().cloned().collect();
        for e in execs {
            e.shutdown().await;
        }
        // Last, so the final strategy_status events still reach StreamEvents clients.
        self.close_streams();
        tracing::info!(
            stopped = controls.len(),
            "engine shut down; live orders left open"
        );
    }

    /// Ends every open StreamMarket / StreamEvents with UNAVAILABLE "engine shutting down" and
    /// refuses new ones, so tonic's graceful shutdown can finish. Idempotent.
    pub fn close_streams(&self) {
        if !self.closing.send_replace(true) {
            tracing::info!(
                market_streams = self.open_market_streams.load(Ordering::SeqCst),
                event_streams = self.open_event_streams.load(Ordering::SeqCst),
                "closing server streams"
            );
        }
    }

    /// Resolves once [`Engine::close_streams`] was called (immediately if it already was).
    pub(crate) fn closed(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut rx = self.closing.subscribe();
        async move {
            let _ = rx.wait_for(|c| *c).await;
        }
    }

    /// Whether [`Engine::close_streams`] was called.
    pub(crate) fn is_closing(&self) -> bool {
        *self.closing.borrow()
    }

    /// (open StreamMarket, open StreamEvents) server streams.
    pub fn open_streams(&self) -> (usize, usize) {
        (
            self.open_market_streams.load(Ordering::SeqCst),
            self.open_event_streams.load(Ordering::SeqCst),
        )
    }

    /// Registers one open StreamMarket.
    pub(crate) fn market_stream_guard(&self) -> StreamGuard {
        StreamGuard::new(&self.open_market_streams)
    }

    /// Registers one open StreamEvents.
    pub(crate) fn event_stream_guard(&self) -> StreamGuard {
        StreamGuard::new(&self.open_event_streams)
    }

    /// The last `config.backfill_candles` closed candles of (symbol, interval), oldest first,
    /// from the public market data (the klines fetch warmup uses). A fetch error is logged and
    /// yields no candles: StreamMarket then continues live-only.
    pub(crate) async fn backfill(&self, symbol: &Symbol, interval: Interval) -> Vec<Candle> {
        let n = self.config.backfill_candles;
        if n == 0 {
            return Vec::new();
        }
        let now = self.clock.now_ms();
        // n closed bars plus the forming one (dropped by the adapter / filtered below).
        let span = interval.duration_ms().saturating_mul(i64::from(n) + 1);
        let limit = n.saturating_add(1).min(MAX_KLINES_PER_REQUEST);
        match self
            .md
            .klines(symbol, interval, now.saturating_sub(span), now, limit)
            .await
        {
            Ok(v) => {
                let mut closed: Vec<Candle> = v.into_iter().filter(|c| c.closed).collect();
                closed.sort_by_key(|c| c.open_time_ms);
                closed.dedup_by_key(|c| c.open_time_ms);
                let skip = closed.len().saturating_sub(usize::from(n));
                closed.drain(..skip);
                closed
            }
            Err(e) => {
                tracing::warn!(%symbol, interval = interval.as_str(), error = %e, "candle backfill failed; streaming live only");
                Vec::new()
            }
        }
    }

    /// Closed 1m candles of `symbol` from `from_ms` (clamped to the last 30 days) to now, oldest
    /// first, paginated by 1000 klines from the public market data (GET only). The API asks for
    /// this so it can store every minute since a strategy started. Other intervals, or a start
    /// that is not in the past, fall back to [`Engine::backfill`]. A fetch error keeps the pages
    /// already read.
    pub(crate) async fn backfill_since(
        &self,
        symbol: &Symbol,
        interval: Interval,
        from_ms: TsMs,
    ) -> Vec<Candle> {
        let now = self.clock.now_ms();
        if interval != Interval::M1 || from_ms >= now {
            return self.backfill(symbol, interval).await;
        }
        let floor = now.saturating_sub(MAX_BACKFILL_SINCE_DAYS * 24 * 60 * 60 * 1000);
        let mut cursor = from_ms.max(floor);
        let step = interval.duration_ms();
        let mut out: Vec<Candle> = Vec::new();
        for _ in 0..MAX_BACKFILL_PAGES {
            match self
                .md
                .klines(symbol, interval, cursor, now, MAX_KLINES_PER_REQUEST)
                .await
            {
                Ok(v) => {
                    let raw = v.len();
                    let mut page: Vec<Candle> = v
                        .into_iter()
                        .filter(|c| c.closed && c.open_time_ms >= cursor)
                        .collect();
                    page.sort_by_key(|c| c.open_time_ms);
                    page.dedup_by_key(|c| c.open_time_ms);
                    let Some(last) = page.last().map(|c| c.open_time_ms) else {
                        break;
                    };
                    out.extend(page);
                    cursor = last + step;
                    if raw < usize::from(MAX_KLINES_PER_REQUEST) {
                        break;
                    }
                }
                Err(e) => {
                    tracing::warn!(%symbol, error = %e, "1m backfill failed; keeping what was fetched");
                    break;
                }
            }
        }
        out
    }

    /// Clears the kill switch and emits `resumed`. Strategies stay stopped.
    pub async fn resume(&self, reason: &str) {
        let _guard = self.halt_lock.lock().await;
        self.kill.resume();
        self.emitter().emit(EventPayload::Resumed {
            reason: reason.to_string(),
        });
        tracing::info!(reason, "engine resumed");
    }

    /// GetStatus snapshot.
    pub(crate) fn status(&self) -> pb::GetStatusResponse {
        let strategies = lock(&self.strategies)
            .iter()
            .map(|(id, e)| {
                let s = lock(&e.shared);
                pb::StrategyRuntime {
                    strategy_id: id.to_string(),
                    kind: convert::strategy_kind_to_pb(e.kind).into(),
                    symbol: e.symbol.to_string(),
                    mode: convert::mode_to_pb(e.mode).into(),
                    state: convert::strategy_state_to_pb(s.state).into(),
                    position: Some(convert::position_to_pb(&s.position)),
                    open_orders: s.open_orders.values().map(convert::order_to_pb).collect(),
                }
            })
            .collect();
        pb::GetStatusResponse {
            engine_run_id: self.bus.run_id().to_string(),
            last_seq: self.bus.last_seq(),
            halted: self.kill.is_halted(),
            live_enabled: self.config.live_enabled,
            version: env!("CARGO_PKG_VERSION").to_string(),
            started_ms: self.started_ms,
            strategies,
        }
    }

    /// The top of book receiver, trades and candles for StreamMarket.
    pub(crate) async fn market_streams(
        &self,
        symbol: &Symbol,
        interval: Interval,
    ) -> Result<
        (
            watch::Receiver<Option<TopOfBook>>,
            broadcast::Receiver<makerbook_domain::Trade>,
            broadcast::Receiver<Candle>,
        ),
        Status,
    > {
        let m = self.market(symbol, interval).await?;
        Ok((
            m.feed.top_of_book(),
            m.feed.subscribe_trades(),
            m.feed.subscribe_candles(),
        ))
    }
}

impl Drop for Engine {
    /// Stops the user stream and the live reconcile loops; never cancels orders.
    fn drop(&mut self) {
        if let Some(v) = self.live.get_mut().as_ref() {
            v.user_stream.abort();
        }
        for e in lock(&self.live_execs).values() {
            e.stop_background();
        }
    }
}

/// Market data whose streams report to a [`WsObserver`]: lag = engine clock − event time of
/// each trade / depth update, and a reconnect for the first item after a `Disconnected`.
/// Wraps the testnet venue, whose WebSocket has no observer of its own (F8). The label is
/// `testnet/<symbol lowercase>` (bounded: the configured symbols).
pub(crate) struct ObservedMarketData {
    inner: Arc<dyn MarketData>,
    observer: Arc<dyn WsObserver>,
    clock: Arc<dyn Clock>,
}

impl ObservedMarketData {
    pub(crate) fn new(
        inner: Arc<dyn MarketData>,
        observer: Arc<dyn WsObserver>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            inner,
            observer,
            clock,
        }
    }
}

#[async_trait::async_trait]
impl MarketData for ObservedMarketData {
    fn exchange(&self) -> &'static str {
        self.inner.exchange()
    }

    async fn subscribe(
        &self,
        symbol: &Symbol,
        streams: &[StreamKind],
    ) -> Result<MarketStream, ExchangeError> {
        let stream = self.inner.subscribe(symbol, streams).await?;
        let observer = Arc::clone(&self.observer);
        let clock = Arc::clone(&self.clock);
        let label = format!("testnet/{}", symbol.to_string().to_ascii_lowercase());
        let mut disconnected = false;
        Ok(Box::pin(stream.inspect(move |item| match item {
            Ok(ev) => {
                if std::mem::take(&mut disconnected) {
                    observer.on_reconnect(&label);
                }
                let event_ms = match ev {
                    MarketEvent::Trade(t) => Some(t.ts_ms),
                    MarketEvent::Depth(d) => Some(d.ts_ms),
                    MarketEvent::Candle(_) => None,
                };
                if let Some(e) = event_ms {
                    observer.on_lag_ms(clock.now_ms() - e);
                }
            }
            Err(ExchangeError::Disconnected) => disconnected = true,
            Err(_) => {}
        })))
    }

    async fn depth_snapshot(
        &self,
        symbol: &Symbol,
        limit: u16,
    ) -> Result<BookSnapshot, ExchangeError> {
        self.inner.depth_snapshot(symbol, limit).await
    }

    async fn klines(
        &self,
        symbol: &Symbol,
        interval: Interval,
        start_ms: TsMs,
        end_ms: TsMs,
        limit: u16,
    ) -> Result<Vec<Candle>, ExchangeError> {
        self.inner
            .klines(symbol, interval, start_ms, end_ms, limit)
            .await
    }

    async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError> {
        self.inner.symbol_rules(symbol).await
    }
}

/// Market data whose streams stamp `makerbook_market_last_event_timestamp_seconds{feed}` with
/// the engine clock on every trade, depth update or candle (market-data-stale alert). The feed
/// label is `<venue>/<symbol lowercase>` (bounded: two venues × the configured symbols).
pub(crate) struct StampedMarketData {
    inner: Arc<dyn MarketData>,
    venue: &'static str,
    metrics: EngineMetrics,
    clock: Arc<dyn Clock>,
}

impl StampedMarketData {
    pub(crate) fn new(
        inner: Arc<dyn MarketData>,
        venue: &'static str,
        metrics: EngineMetrics,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            inner,
            venue,
            metrics,
            clock,
        }
    }
}

#[async_trait::async_trait]
impl MarketData for StampedMarketData {
    fn exchange(&self) -> &'static str {
        self.inner.exchange()
    }

    async fn subscribe(
        &self,
        symbol: &Symbol,
        streams: &[StreamKind],
    ) -> Result<MarketStream, ExchangeError> {
        let stream = self.inner.subscribe(symbol, streams).await?;
        let metrics = self.metrics.clone();
        let clock = Arc::clone(&self.clock);
        let label = format!("{}/{}", self.venue, symbol.to_string().to_ascii_lowercase());
        Ok(Box::pin(stream.inspect(move |item| {
            if item.is_ok() {
                metrics.on_market_event(&label, clock.now_ms());
            }
        })))
    }

    async fn depth_snapshot(
        &self,
        symbol: &Symbol,
        limit: u16,
    ) -> Result<BookSnapshot, ExchangeError> {
        self.inner.depth_snapshot(symbol, limit).await
    }

    async fn klines(
        &self,
        symbol: &Symbol,
        interval: Interval,
        start_ms: TsMs,
        end_ms: TsMs,
        limit: u16,
    ) -> Result<Vec<Candle>, ExchangeError> {
        self.inner
            .klines(symbol, interval, start_ms, end_ms, limit)
            .await
    }

    async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError> {
        self.inner.symbol_rules(symbol).await
    }
}

fn is_active(s: StrategyState) -> bool {
    matches!(
        s,
        StrategyState::Starting | StrategyState::Running | StrategyState::Stopping
    )
}

/// Keeps the account's user-data stream running: execution reports go to the symbol's live
/// executor; every (re)subscribe triggers a reconcile of all live executors. Resubscribes when
/// the credentials change.
fn is_makerbook_id(id: &ClientOrderId) -> bool {
    id.as_str().starts_with(MAKERBOOK_ID_PREFIX)
}

/// Forwards the events of makerbook orders that no strategy owns to the event bus (C4 §4):
/// first what the executor already holds (each order, its kept fills, the order again), then
/// live events; after a lag the snapshot is sent again. Writes are idempotent in the API.
/// Ends when the executor goes away.
async fn forward_unowned(exec: Arc<LiveExecutor>, em: Emitter) {
    let mut rx = exec.subscribe();
    let snapshot = |exec: &LiveExecutor| {
        for (o, fills) in exec.unowned() {
            if !is_makerbook_id(&o.client_order_id) {
                continue;
            }
            em.emit(EventPayload::OrderUpdate(o.clone()));
            if !fills.is_empty() {
                for f in fills {
                    em.emit(EventPayload::Fill(f));
                }
                em.emit(EventPayload::OrderUpdate(o));
            }
        }
    };
    snapshot(&exec);
    loop {
        match rx.recv().await {
            Ok(ExecEvent::Fill(f)) => {
                if f.strategy_id.is_none() && is_makerbook_id(&f.client_order_id) {
                    em.emit(EventPayload::Fill(f));
                }
            }
            Ok(ExecEvent::OrderUpdate(o)) => {
                if o.strategy_id.is_none() && is_makerbook_id(&o.client_order_id) {
                    em.emit(EventPayload::OrderUpdate(o));
                }
            }
            Err(RecvError::Lagged(n)) => {
                tracing::warn!(skipped = n, "unowned forwarder lagged; resending snapshot");
                snapshot(&exec);
            }
            Err(RecvError::Closed) => return,
        }
    }
}

async fn user_stream_task(
    venue: Arc<SwitchableExchange>,
    execs: LiveExecs,
    mut generation: watch::Receiver<u64>,
) {
    let mut backoff = Backoff::new(1_000, 30_000);
    loop {
        generation.borrow_and_update();
        let mut stream = match venue.user_stream().await {
            Ok(s) => {
                backoff.reset();
                s
            }
            Err(e) => {
                let delay = backoff.next_delay_ms();
                tracing::warn!(error = %e, delay_ms = delay, "user stream subscribe failed");
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
                    r = generation.changed() => if r.is_err() { return },
                }
                continue;
            }
        };
        loop {
            tokio::select! {
                r = generation.changed() => {
                    if r.is_err() {
                        return;
                    }
                    tracing::info!("credentials changed; resubscribing user stream");
                    break;
                }
                ev = stream.next() => match ev {
                    Some(UserStreamEvent::Subscribed) => {
                        let all: Vec<Arc<LiveExecutor>> = lock(&execs).values().cloned().collect();
                        for e in all {
                            if let Err(err) = e.reconcile().await {
                                tracing::warn!(symbol = %e.symbol(), error = %err, "reconcile after subscribe failed");
                            }
                        }
                    }
                    Some(UserStreamEvent::Execution { order, fill }) => {
                        let exec = lock(&execs).get(&order.symbol).cloned();
                        if let Some(e) = exec {
                            e.on_execution(&order, fill.as_ref());
                        }
                    }
                    Some(UserStreamEvent::Disconnected) => {
                        tracing::warn!("user stream disconnected; reconnecting");
                    }
                    None => break,
                },
            }
        }
    }
}

/// Re-reads the symbol's status/filters (and, with `rules`, its rules) from the venue into
/// `exec`. Errors are logged; the executor keeps what it had.
async fn refresh_live_rules(exec: &LiveExecutor, venue: &SwitchableExchange, rules: bool) {
    let symbol = exec.symbol().clone();
    if rules {
        match venue.symbol_rules(&symbol).await {
            Ok(r) => {
                if r != exec.rules() {
                    tracing::warn!(%symbol, ?r, "exchange rules changed");
                }
                exec.set_rules(r);
            }
            Err(e) => tracing::warn!(%symbol, error = %e, "exchange rules refresh failed"),
        }
    }
    match makerbook_market::SymbolFilterSource::symbol_filters(venue, &symbol).await {
        Ok(f) => {
            if !f.is_trading() {
                tracing::warn!(%symbol, status = %f.status, "symbol not trading; orders refused");
            }
            exec.set_filters(Some(f));
        }
        Err(ExchangeError::Unsupported(_)) => {}
        Err(e) => tracing::warn!(%symbol, error = %e, "exchange filters refresh failed"),
    }
}

/// Refreshes a live executor's rules hourly (by either clock, so a suspend does not postpone
/// it), or within a minute of a -1013 reject. Ends when the executor is dropped.
async fn keep_live_rules_fresh(
    exec: std::sync::Weak<LiveExecutor>,
    venue: Arc<SwitchableExchange>,
    clock: Arc<dyn Clock>,
) {
    let (mut at, mut wall) = (Instant::now(), clock.now_ms());
    loop {
        tokio::time::sleep(RULES_CHECK_EVERY).await;
        let Some(e) = exec.upgrade() else { return };
        if elapsed_either(at, wall, clock.now_ms()) >= RULES_REFRESH_EVERY || e.rules_stale() {
            refresh_live_rules(&e, &venue, true).await;
            (at, wall) = (Instant::now(), clock.now_ms());
        }
    }
}

/// Time since (`at`, `wall_ms`) by whichever clock says more: the monotonic clock stops while
/// the host is suspended (`systemctl suspend`), the wall clock keeps going.
fn elapsed_either(at: Instant, wall_ms: TsMs, now_wall_ms: TsMs) -> Duration {
    let wall = u64::try_from(now_wall_ms.saturating_sub(wall_ms)).unwrap_or(0);
    at.elapsed().max(Duration::from_millis(wall))
}

/// A trend_vol catch-up close must have closed at most this long ago (2 intervals).
fn catch_up_max_age_ms(interval: Interval) -> i64 {
    interval.duration_ms().saturating_mul(2)
}

/// Age of `tob` when it is older than `max_age_ms` (None = fresh, or no book: the risk check
/// handles a missing book).
fn stale_tob_age(now_ms: TsMs, tob: Option<&TopOfBook>, max_age_ms: i64) -> Option<i64> {
    let age = now_ms.saturating_sub(tob?.ts_ms);
    (age > max_age_ms).then_some(age)
}

/// Metrics label of a risk reject code (= its serde snake_case name).
fn reject_code(c: RejectCode) -> &'static str {
    match c {
        RejectCode::Halted => "halted",
        RejectCode::Tripped => "tripped",
        RejectCode::MaxOpenOrders => "max_open_orders",
        RejectCode::InsufficientPosition => "insufficient_position",
        RejectCode::InvalidSignal => "invalid_signal",
        RejectCode::NoMarketData => "no_market_data",
        RejectCode::BelowMinimum => "below_minimum",
        RejectCode::MaxOrder => "max_order",
        RejectCode::MaxPosition => "max_position",
        RejectCode::InsufficientBalance => "insufficient_balance",
        RejectCode::RuleViolation => "rule_violation",
        RejectCode::OrderRate => "order_rate",
        RejectCode::PriceBand => "price_band",
    }
}

/// Sends a stop command and waits for the reply (canceled order count).
async fn send_stop(
    control: &mpsc::Sender<StopCmd>,
    cancel_open: bool,
    message: Option<&'static str>,
) -> Option<u32> {
    let (reply, rx) = oneshot::channel();
    control
        .send(StopCmd {
            cancel_open,
            message,
            reply,
        })
        .await
        .ok()?;
    tokio::time::timeout(STOP_TIMEOUT, rx).await.ok()?.ok()
}

/// One running strategy.
struct StrategyTask {
    id: StrategyId,
    symbol: Symbol,
    strategy: Box<dyn Strategy>,
    risk: RiskManager,
    position: Position,
    quote_balance: Decimal,
    /// Own open orders, latest state.
    open: BTreeMap<ClientOrderId, Order>,
    /// Every client_order_id this strategy created.
    owned: BTreeSet<ClientOrderId>,
    /// Fills waiting for the order_update that follows them.
    pending_fills: BTreeMap<ClientOrderId, Vec<Fill>>,
    /// Live restart: fills with ts_ms <= this are already in the restored position (still
    /// emitted, so the API records any it lacks, but not applied again).
    settled_through_ms: Option<TsMs>,
    exec: Arc<dyn Executor>,
    mode: Mode,
    /// Live only: account balances for the quote cap.
    account: Option<Arc<dyn Exchange>>,
    rules: SymbolRules,
    /// Live only: the symbol's executor, whose (refreshed) rules replace `rules`.
    live_exec: Option<Arc<LiveExecutor>>,
    tob: watch::Receiver<Option<TopOfBook>>,
    em: Emitter,
    shared: Arc<Mutex<Shared>>,
    /// Entry orders are refused when the top of book is older than this.
    max_tob_age_ms: i64,
    /// Resting orders older than this many candles are canceled (0 = never).
    order_ttl_candles: u32,
    /// Live on mainnet: (cap, shared at-risk book). Buys that would exceed the cap are refused.
    mainnet_cap: Option<(Decimal, Arc<AtRiskBook>)>,
    /// Last close (mark price for the at-risk value).
    mark: Decimal,
    /// A close decided late through the normal candle path once the top of book is fresh
    /// (orders need one), unless a live close comes first: trend_vol's latest warm-up close
    /// at start, or (any kind) the latest close missed during a gap.
    catch_up: Option<Candle>,
    /// REST klines to fill candle gaps.
    md: Arc<dyn MarketData>,
    /// The feed's outage/resync counter (see `MarketFeedHandle::resyncs`).
    resync: watch::Receiver<u64>,
    /// Close time of the newest candle fed to the strategy (or pending as `catch_up`). Live
    /// candles at or before it are duplicates.
    last_close_ms: TsMs,
    /// Engine time the last feed resync was seen: aggregated live candles whose window was
    /// open then may be partial and are taken from REST instead.
    last_resync_ms: Option<TsMs>,
    gap_check_every: Duration,
}

impl StrategyTask {
    async fn run(
        mut self,
        mut control: mpsc::Receiver<StopCmd>,
        mut candles: broadcast::Receiver<Candle>,
        mut exec_rx: broadcast::Receiver<ExecEvent>,
    ) {
        let mut tob = self.tob.clone();
        let mut resync = self.resync.clone();
        let mut resync_open = true;
        let every = self.gap_check_every;
        let mut gap_tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
        gap_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            if self.catch_up.is_some() && self.fresh_tob(&mut tob) {
                if let Some(c) = self.catch_up.take() {
                    tracing::info!(strategy_id = %self.id, close_time_ms = c.close_time_ms, "catch-up: deciding a late close");
                    if !self.on_candle(&c, &mut exec_rx).await {
                        return;
                    }
                }
            }
            tokio::select! {
                biased;
                cmd = control.recv() => {
                    self.stop(cmd, &mut exec_rx).await;
                    return;
                }
                changed = tob.changed(), if self.catch_up.is_some() => {
                    if changed.is_err() {
                        // No book will come; the next live close decides.
                        self.skip_catch_up();
                    }
                }
                ev = exec_rx.recv() => match ev {
                    Ok(ev) => self.on_exec(ev),
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!(strategy_id = %self.id, skipped = n, "strategy lagged on executor events");
                    }
                    Err(RecvError::Closed) => {
                        self.fail("executor closed".into(), &mut exec_rx).await;
                        return;
                    }
                },
                c = candles.recv() => match c {
                    Ok(c) => {
                        if !self.on_live_candle(c, &mut exec_rx).await {
                            return;
                        }
                    }
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!(strategy_id = %self.id, skipped = n, "strategy lagged on candles");
                    }
                    Err(RecvError::Closed) => {
                        self.fail("market feed closed".into(), &mut exec_rx).await;
                        return;
                    }
                },
                r = resync.changed(), if resync_open => match r {
                    Ok(()) => {
                        resync.borrow_and_update();
                        self.last_resync_ms = Some(self.em.clock.now_ms());
                        self.check_gap().await;
                    }
                    Err(_) => resync_open = false,
                },
                _ = gap_tick.tick() => self.check_gap().await,
            }
        }
    }

    /// The top of book is there and fresh (marks it seen).
    fn fresh_tob(&self, tob: &mut watch::Receiver<Option<TopOfBook>>) -> bool {
        let now = self.em.clock.now_ms();
        tob.borrow_and_update()
            .as_ref()
            .is_some_and(|t| stale_tob_age(now, Some(t), self.max_tob_age_ms).is_none())
    }

    /// A closed candle from the live feed. Duplicates (at or before `last_close_ms`, e.g. a
    /// close already taken from REST after a gap) are dropped. A late one (it closed more
    /// than [`GAP_GRACE_MS`] ago: the feed was frozen, e.g. host suspend) only triggers the
    /// gap check, which takes the closes from REST. Missing closes before an on-time candle
    /// are fetched and fed without orders; after a feed resync an aggregated candle may be
    /// partial, so its REST version is decided instead. Returns false when the task must exit.
    async fn on_live_candle(
        &mut self,
        c: Candle,
        exec_rx: &mut broadcast::Receiver<ExecEvent>,
    ) -> bool {
        let interval = self.strategy.interval();
        if !c.closed || c.symbol != self.symbol || c.interval != interval {
            return true;
        }
        if c.close_time_ms <= self.last_close_ms {
            tracing::debug!(strategy_id = %self.id, close_time_ms = c.close_time_ms, "live close already processed; skipped");
            return true;
        }
        let now = self.em.clock.now_ms();
        if now.saturating_sub(c.close_time_ms) > GAP_GRACE_MS {
            tracing::warn!(strategy_id = %self.id, close_time_ms = c.close_time_ms, late_ms = now - c.close_time_ms, "late live close (feed was frozen?); taking closes from REST");
            self.check_gap().await;
            return true;
        }
        // A live close supersedes a pending catch-up (still fed, without orders).
        self.skip_catch_up();
        let gap = c.open_time_ms > self.last_close_ms.saturating_add(1);
        let suspect =
            interval != Interval::M1 && self.last_resync_ms.is_some_and(|r| r >= c.open_time_ms);
        let mut decide = c;
        if gap || suspect {
            let from = self.last_close_ms.saturating_add(1);
            match self
                .closed_klines(from, decide.close_time_ms.saturating_add(1))
                .await
            {
                Ok(rest) => {
                    if gap {
                        tracing::warn!(strategy_id = %self.id, from_ms = from, to_ms = decide.open_time_ms, "candle gap before a live close; feeding the missed closes without orders");
                    }
                    for m in rest {
                        if m.open_time_ms == decide.open_time_ms {
                            if suspect {
                                tracing::info!(strategy_id = %self.id, close_time_ms = m.close_time_ms, "live close may be partial after a feed resync; using the REST close");
                                decide = m;
                            }
                        } else if m.close_time_ms < decide.open_time_ms {
                            self.feed_without_orders(&m);
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(strategy_id = %self.id, error = %e, "gap klines failed; deciding the live close as is");
                }
            }
        }
        self.last_close_ms = decide.close_time_ms;
        self.on_candle(&decide, exec_rx).await
    }

    /// Missed-close check (every `gap_check_every`, on each feed resync, on a late live
    /// candle), by the engine's wall clock, which keeps going while the host is suspended.
    /// When the next close is overdue, the closes after `last_close_ms` are fetched from REST:
    /// all but the newest are fed without orders, the newest becomes the catch-up (decided
    /// through the normal candle path, with every risk check, once the book is fresh), unless
    /// it is older than 2 intervals. No-op while a catch-up is pending or nothing is overdue.
    async fn check_gap(&mut self) {
        if self.catch_up.is_some() {
            return;
        }
        let interval = self.strategy.interval();
        let now = self.em.clock.now_ms();
        let due = self
            .last_close_ms
            .saturating_add(interval.duration_ms())
            .saturating_add(GAP_GRACE_MS);
        if now < due {
            return;
        }
        let from = self.last_close_ms.saturating_add(1);
        let mut missed = match self.closed_klines(from, now).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(strategy_id = %self.id, error = %e, "missed-close klines failed; retrying later");
                return;
            }
        };
        missed.retain(|c| c.close_time_ms < now);
        let Some(latest) = missed.pop() else {
            tracing::debug!(strategy_id = %self.id, "close overdue but not on REST yet; retrying later");
            return;
        };
        tracing::warn!(strategy_id = %self.id, missed = missed.len() + 1, latest_close_ms = latest.close_time_ms, "missed closes (feed gap, e.g. host suspend); catching up");
        for m in &missed {
            self.feed_without_orders(m);
        }
        let age = now.saturating_sub(latest.close_time_ms);
        if age <= catch_up_max_age_ms(interval) {
            self.last_close_ms = latest.close_time_ms;
            self.catch_up = Some(latest);
        } else {
            tracing::info!(strategy_id = %self.id, age_ms = age, "latest missed close is older than 2 intervals; fed without orders, waiting for the next close");
            self.feed_without_orders(&latest);
        }
    }

    /// Closed candles of the strategy's symbol/interval with open time in [from_ms, to_ms),
    /// after `last_close_ms`, oldest first (the newest 1000 windows at most).
    fn closed_klines(
        &self,
        from_ms: TsMs,
        to_ms: TsMs,
    ) -> impl std::future::Future<Output = Result<Vec<Candle>, ExchangeError>> + Send + 'static
    {
        let (md, symbol) = (Arc::clone(&self.md), self.symbol.clone());
        let (interval, after) = (self.strategy.interval(), self.last_close_ms);
        async move {
            let d = interval.duration_ms();
            let max_span = d.saturating_mul(i64::from(MAX_KLINES_PER_REQUEST));
            let newest_from = interval
                .align(to_ms.saturating_sub(max_span))
                .saturating_add(d);
            let from_ms = from_ms.max(newest_from);
            let windows = to_ms.saturating_sub(from_ms) / d + 1;
            let limit = u16::try_from(windows)
                .unwrap_or(MAX_KLINES_PER_REQUEST)
                .min(MAX_KLINES_PER_REQUEST);
            let mut v = md.klines(&symbol, interval, from_ms, to_ms, limit).await?;
            v.retain(|c| {
                c.closed && c.symbol == symbol && c.interval == interval && c.close_time_ms > after
            });
            v.sort_by_key(|c| c.open_time_ms);
            v.dedup_by_key(|c| c.open_time_ms);
            Ok(v)
        }
    }

    /// Feeds a pending catch-up close to the strategy without acting on it, so its history
    /// stays complete for the next close.
    fn skip_catch_up(&mut self) {
        let Some(c) = self.catch_up.take() else {
            return;
        };
        tracing::info!(strategy_id = %self.id, close_time_ms = c.close_time_ms, "catch-up skipped: no fresh top of book before the next close");
        self.feed_without_orders(&c);
    }

    /// Feeds a close to the strategy (history, mark, risk close) and drops its signals.
    fn feed_without_orders(&mut self, c: &Candle) {
        self.last_close_ms = self.last_close_ms.max(c.close_time_ms);
        self.mark = c.close;
        self.risk.on_close(c.close);
        let view = strategy_view(&self.position, &self.rules, c.close);
        let ctx = StrategyContext {
            position: &view,
            quote_balance: self.quote_balance - self.reserved(),
            top_of_book: None,
            open_orders: self.open.len(),
        };
        let _ = self.strategy.on_candle(c, &ctx);
    }

    fn reserved(&self) -> Decimal {
        self.open
            .values()
            .filter(|o| o.side == Side::Buy)
            .map(|o| o.price.unwrap_or(Decimal::ZERO) * (o.qty - o.filled_qty))
            .sum()
    }

    fn sync_shared(&self) {
        let mut s = lock(&self.shared);
        s.position = self.position.clone();
        s.open_orders = self.open.clone();
        s.risk_carry = Some(self.risk.carry());
        drop(s);
        if let Some((_, book)) = &self.mainnet_cap {
            book.set(self.id, self.at_risk_now());
        }
    }

    /// This strategy's quote at risk: position at mark + open buy notional.
    fn at_risk_now(&self) -> Decimal {
        mainnet::at_risk(self.position.qty, self.mark, self.reserved())
    }

    /// Returns false when the task must exit.
    async fn on_candle(
        &mut self,
        c: &Candle,
        exec_rx: &mut broadcast::Receiver<ExecEvent>,
    ) -> bool {
        if !c.closed || c.symbol != self.symbol || c.interval != self.strategy.interval() {
            return true;
        }
        let received = Instant::now();
        // Apply any executor events that happened before this candle.
        self.drain(exec_rx);
        self.expire_resting(c, exec_rx).await;
        self.mark = c.close;
        let equity = self.quote_balance + self.position.qty * c.close;
        self.risk.on_close(c.close);
        if let Some(breach) = self.risk.on_mark(equity, c.close_time_ms) {
            self.on_breach(breach.reason, exec_rx).await;
        }
        let tob = self.tob.borrow().clone();
        // Untradable fee dust counts as flat for the strategy.
        let view = strategy_view(&self.position, &self.rules, c.close);
        let ctx = StrategyContext {
            position: &view,
            quote_balance: self.quote_balance - self.reserved(),
            top_of_book: tob.as_ref(),
            open_orders: self.open.len(),
        };
        let mut signals = self.strategy.on_candle(c, &ctx);
        if self.strategy.kind() == StrategyKind::TrendVol {
            // trend_vol rebalances below the venue's min notional would be rejected by the
            // precheck every candle; skip them (exits to flat are exempt).
            let min = match &self.live_exec {
                Some(live) => live.rules().min_notional,
                None => self.rules.min_notional,
            };
            signals.retain(|s| {
                let small = below_min_notional(s, c.close, min);
                if small {
                    tracing::info!(strategy_id = %self.id, side = ?s.side, size = ?s.size, min_notional = %min, "trend_vol rebalance skipped: below min notional");
                }
                !small
            });
        }
        for s in signals {
            self.on_signal(s, c, tob.as_ref(), received).await;
        }
        self.sync_shared();
        true
    }

    /// Order TTL (checklist #2/#3): cancels resting limit orders placed at least
    /// `order_ttl_candles` intervals before this candle closed, so a stale entry (or the
    /// unfilled rest of a partially filled buy) never blocks the strategy forever; the
    /// strategy then decides again on this candle. Fills already received are kept.
    async fn expire_resting(&mut self, c: &Candle, exec_rx: &mut broadcast::Receiver<ExecEvent>) {
        if self.order_ttl_candles == 0 {
            return;
        }
        let ttl_ms = self
            .strategy
            .interval()
            .duration_ms()
            .saturating_mul(i64::from(self.order_ttl_candles));
        let expired: Vec<ClientOrderId> = self
            .open
            .values()
            .filter(|o| o.order_type != makerbook_domain::OrderType::Market)
            .filter(|o| o.status != makerbook_domain::OrderStatus::PendingNew)
            .filter(|o| c.close_time_ms.saturating_sub(o.created_ms) >= ttl_ms)
            .map(|o| o.client_order_id.clone())
            .collect();
        if expired.is_empty() {
            return;
        }
        for id in expired {
            match self.exec.cancel(&self.symbol, &id).await {
                Ok(_) => {
                    tracing::info!(strategy_id = %self.id, client_order_id = id.as_str(), ttl_candles = self.order_ttl_candles, "resting order expired; canceled");
                }
                Err(e) => {
                    tracing::warn!(strategy_id = %self.id, client_order_id = id.as_str(), error = %e, "expired order cancel failed");
                }
            }
        }
        // Cancels emit their order_update synchronously; apply them before deciding.
        self.drain(exec_rx);
    }

    /// `received` = when the closed candle arrived (tick→order latency starts there).
    async fn on_signal(
        &mut self,
        s: Signal,
        c: &Candle,
        tob: Option<&TopOfBook>,
        received: Instant,
    ) {
        self.em.emit(EventPayload::Signal(s.clone()));
        if s.side == Side::Buy {
            // Never enter on a stale book (checklist #5): a silent feed keeps the last
            // top of book for up to the WS idle timeout.
            if let Some(age) = stale_tob_age(self.em.clock.now_ms(), tob, self.max_tob_age_ms) {
                self.reject(
                    s,
                    "stale_market_data",
                    format!(
                        "top of book is {age} ms old (max {} ms)",
                        self.max_tob_age_ms
                    ),
                );
                return;
            }
        }
        let mut quote_available = self.quote_balance - self.reserved();
        if let Some(account) = &self.account {
            // Live: never more than the account's free quote (free already excludes locked).
            match account.balances().await {
                Ok(b) => {
                    let free = b
                        .iter()
                        .find(|x| x.asset == self.symbol.quote())
                        .map_or(Decimal::ZERO, |x| x.free);
                    quote_available = quote_available.min(free);
                }
                Err(e) => {
                    self.reject(
                        s,
                        "account_unavailable",
                        format!("account balances unavailable: {e}"),
                    );
                    return;
                }
            }
        }
        if let Some(live) = &self.live_exec {
            self.rules = live.rules();
        }
        let rules = self.rules.clone();
        let input = RiskInput {
            signal: &s,
            position: &self.position,
            quote_available,
            open_orders: self.open.len(),
            top_of_book: tob,
            mark_price: c.close,
            rules: &rules,
        };
        let req = match self.risk.check(
            &input,
            ClientOrderId::new_random(),
            self.mode,
            c.close_time_ms,
        ) {
            Ok(req) => req,
            Err(rej) => {
                self.reject(s, reject_code(rej.code), rej.reason);
                return;
            }
        };
        if let (Some((cap, book)), Side::Buy) = (&self.mainnet_cap, req.side) {
            // Market orders carry no price: value them at the ask (else the close).
            let px = req
                .price
                .or_else(|| tob.map(|t| t.ask.price))
                .unwrap_or(c.close);
            let now = book.others(self.id) + self.at_risk_now();
            if let Err(reason) = mainnet::check_order(now, px * req.qty, *cap) {
                self.reject(s, "mainnet_cap", reason);
                return;
            }
        }
        self.owned.insert(req.client_order_id.clone());
        let id = req.client_order_id.clone();
        let submitted = self.exec.submit(req).await;
        self.em.metrics.observe_tick_to_order(received.elapsed());
        match submitted {
            Ok(order) => {
                if order.status.is_open() {
                    self.open.insert(order.client_order_id.clone(), order);
                }
            }
            Err(ExecError::Exchange(e)) => {
                // Outcome unknown (checklist #4): the order may exist. It stays pending in the
                // executor until reconcile settles it; count it as open so its quote stays
                // reserved and no second order is sent for the same signal meanwhile.
                let pending = self
                    .exec
                    .open_orders()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .find(|o| o.client_order_id == id);
                if let Some(o) = pending {
                    tracing::warn!(strategy_id = %self.id, client_order_id = id.as_str(), error = %e, "submit outcome unknown; order kept pending");
                    self.open.insert(id, o);
                }
                self.reject(s, "executor", format!("executor: {e}"));
            }
            Err(e) => {
                let (code, reason) = match e {
                    ExecError::Halted => ("halted", "trading halted".to_string()),
                    other => ("executor", format!("executor: {other}")),
                };
                self.reject(s, code, reason);
            }
        }
    }

    /// `code` is the bounded metrics label (risk reject code, or an engine-side reason).
    fn reject(&self, signal: Signal, code: &'static str, reason: String) {
        tracing::info!(strategy_id = %self.id, code, %reason, "signal rejected");
        self.em.metrics.on_rejection(code);
        self.em.emit(EventPayload::RiskRejected {
            strategy_id: self.id,
            signal,
            reason,
        });
    }

    fn on_exec(&mut self, ev: ExecEvent) {
        match ev {
            ExecEvent::Fill(f) => {
                if !self.owned.contains(&f.client_order_id) {
                    return;
                }
                self.em.emit(EventPayload::Fill(f.clone()));
                if self.settled_through_ms.is_some_and(|t| f.ts_ms <= t) {
                    return;
                }
                self.pending_fills
                    .entry(f.client_order_id.clone())
                    .or_default()
                    .push(f);
            }
            ExecEvent::OrderUpdate(o) => {
                if !self.owned.contains(&o.client_order_id) {
                    return;
                }
                self.em.emit(EventPayload::OrderUpdate(o.clone()));
                let id = o.client_order_id.clone();
                if o.status.is_open() {
                    self.open.insert(id.clone(), o);
                } else {
                    self.open.remove(&id);
                }
                if let Some(fills) = self.pending_fills.remove(&id) {
                    for f in fills {
                        self.apply_fill(&f);
                    }
                    self.em.emit(EventPayload::Position(self.position.clone()));
                }
                self.sync_shared();
            }
        }
    }

    fn apply_fill(&mut self, f: &Fill) {
        if let Err(e) = self.position.apply_fill(f) {
            tracing::error!(strategy_id = %self.id, error = %e, "could not apply fill to position");
            return;
        }
        let notional = f.price * f.qty;
        match f.side {
            Side::Buy => self.quote_balance -= notional,
            Side::Sell => self.quote_balance += notional,
        }
        if f.fee_asset == self.symbol.quote() {
            self.quote_balance -= f.fee;
        } else if f.fee_asset != self.symbol.base() {
            // E.g. BNB: no price for it here, so it is not converted into quote PnL. Flag it
            // rather than count it as zero.
            tracing::warn!(
                strategy_id = %self.id,
                client_order_id = f.client_order_id.as_str(),
                fee = %f.fee,
                fee_asset = %f.fee_asset,
                "fee in a non-symbol asset is not converted to quote (unconverted)"
            );
        }
        self.strategy.on_fill(f);
    }

    fn drain(&mut self, exec_rx: &mut broadcast::Receiver<ExecEvent>) {
        loop {
            match exec_rx.try_recv() {
                Ok(ev) => self.on_exec(ev),
                Err(broadcast::error::TryRecvError::Lagged(n)) => {
                    tracing::warn!(strategy_id = %self.id, skipped = n, "strategy lagged on executor events");
                }
                Err(_) => break,
            }
        }
    }

    async fn cancel_open(&mut self, exec_rx: &mut broadcast::Receiver<ExecEvent>) -> u32 {
        self.drain(exec_rx);
        let mut n = 0u32;
        let ids: Vec<ClientOrderId> = self.open.keys().cloned().collect();
        for id in ids {
            match self.exec.cancel(&self.symbol, &id).await {
                Ok(_) => n += 1,
                Err(e) => {
                    tracing::debug!(client_order_id = id.as_str(), error = %e, "cancel skipped")
                }
            }
        }
        // Cancels emit their order_update synchronously; apply them now.
        self.drain(exec_rx);
        n
    }

    async fn stop(&mut self, cmd: Option<StopCmd>, exec_rx: &mut broadcast::Receiver<ExecEvent>) {
        let cancel = cmd.as_ref().is_none_or(|c| c.cancel_open);
        let canceled = if cancel {
            self.cancel_open(exec_rx).await
        } else {
            self.drain(exec_rx);
            0
        };
        let message = cmd.as_ref().and_then(|c| c.message).map(str::to_string);
        for state in [StrategyState::Stopping, StrategyState::Stopped] {
            lock(&self.shared).state = state;
            self.em.status(self.id, state, message.clone());
        }
        self.sync_shared();
        self.em.metrics.strategies_running.dec();
        tracing::info!(strategy_id = %self.id, canceled, "strategy stopped");
        if let Some(c) = cmd {
            let _ = c.reply.send(canceled);
        }
    }

    /// Breach policy (same as the backtest runner): stop new entries (cancel open buys; risk
    /// now rejects buys) and keep running so the strategy can still exit.
    async fn on_breach(&mut self, reason: String, exec_rx: &mut broadcast::Receiver<ExecEvent>) {
        tracing::warn!(strategy_id = %self.id, %reason, "risk breach: entries blocked, exits allowed");
        self.drain(exec_rx);
        let buys: Vec<ClientOrderId> = self
            .open
            .values()
            .filter(|o| o.side == Side::Buy)
            .map(|o| o.client_order_id.clone())
            .collect();
        for id in buys {
            if let Err(e) = self.exec.cancel(&self.symbol, &id).await {
                tracing::debug!(client_order_id = id.as_str(), error = %e, "breach cancel skipped");
            }
        }
        self.drain(exec_rx);
        self.em.status(
            self.id,
            StrategyState::Running,
            Some(format!(
                "risk breach: {reason}; entries blocked, exits allowed"
            )),
        );
        self.sync_shared();
    }

    async fn fail(&mut self, reason: String, exec_rx: &mut broadcast::Receiver<ExecEvent>) {
        tracing::warn!(strategy_id = %self.id, %reason, "strategy error");
        lock(&self.shared).state = StrategyState::Error;
        self.em.metrics.strategies_running.dec();
        self.em.status(self.id, StrategyState::Error, Some(reason));
        self.cancel_open(exec_rx).await;
        self.sync_shared();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::{
        BookSnapshot, ExchangeError, FeeSchedule, MarketEvent, MarketStream, StreamKind,
    };
    use makerbook_exec::ManualClock;
    use makerbook_market::Venue;
    use rust_decimal_macros::dec;
    use tokio_stream::wrappers::UnboundedReceiverStream;

    const T0: TsMs = 1_704_067_200_000;
    const MIN: i64 = 60_000;

    type Tx = mpsc::UnboundedSender<Result<MarketEvent, ExchangeError>>;

    /// Market data the test pushes candles into.
    #[derive(Default)]
    struct FakeMd {
        subs: Mutex<Vec<Tx>>,
        /// History served by `klines`; `None` = the fetch fails.
        history: Mutex<Option<Vec<Candle>>>,
        /// (start_ms, end_ms, limit) of each klines call.
        kline_calls: Mutex<Vec<(TsMs, TsMs, u16)>>,
        /// While set, `symbol_rules` never answers (a stalled venue during a start).
        stall_rules: std::sync::atomic::AtomicBool,
    }

    impl FakeMd {
        fn candle(&self, i: i64, close: Decimal) {
            let c = Candle {
                symbol: Symbol::parse("BTCUSDT").unwrap(),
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
            };
            for tx in lock(&self.subs).iter() {
                let _ = tx.send(Ok(MarketEvent::Candle(c.clone())));
            }
        }

        fn push(&self, item: Result<MarketEvent, ExchangeError>) {
            for tx in lock(&self.subs).iter() {
                let _ = tx.send(item.clone());
            }
        }
    }

    fn closed_candle(open_time_ms: TsMs, closed: bool) -> Candle {
        Candle {
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            interval: Interval::M1,
            open_time_ms,
            close_time_ms: open_time_ms + MIN - 1,
            open: dec!(1),
            high: dec!(1),
            low: dec!(1),
            close: dec!(1),
            volume: dec!(1),
            quote_volume: dec!(1),
            trades: 1,
            closed,
        }
    }

    fn engine_with(md: Arc<FakeMd>, backfill_candles: u16, now: TsMs) -> Arc<Engine> {
        engine_clock(md, backfill_candles, Arc::new(ManualClock::new(now)))
    }

    fn engine_clock(
        md: Arc<FakeMd>,
        backfill_candles: u16,
        clock: Arc<ManualClock>,
    ) -> Arc<Engine> {
        let config = EngineConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            live_enabled: false,
            fees: FeeSchedule {
                maker_bps: dec!(10),
                taker_bps: dec!(10),
            },
            data_dir: "./data".into(),
            event_buffer: 1000,
            backfill_candles,
            max_tob_age_ms: crate::config::DEFAULT_MAX_TOB_AGE_MS,
            order_ttl_candles: crate::config::DEFAULT_ORDER_TTL_CANDLES,
            venue: Venue::Testnet,
            mainnet_max_at_risk_quote: crate::mainnet::MAINNET_MAX_AT_RISK_QUOTE,
        };
        Engine::new(config, md, clock)
    }

    #[async_trait::async_trait]
    impl MarketData for FakeMd {
        fn exchange(&self) -> &'static str {
            "binance"
        }
        async fn subscribe(
            &self,
            _symbol: &Symbol,
            _streams: &[StreamKind],
        ) -> Result<MarketStream, ExchangeError> {
            let (tx, rx) = mpsc::unbounded_channel();
            lock(&self.subs).push(tx);
            Ok(Box::pin(UnboundedReceiverStream::new(rx)))
        }
        async fn depth_snapshot(
            &self,
            symbol: &Symbol,
            _limit: u16,
        ) -> Result<BookSnapshot, ExchangeError> {
            Ok(BookSnapshot {
                symbol: symbol.clone(),
                last_update_id: 0,
                bids: vec![],
                asks: vec![],
            })
        }
        async fn klines(
            &self,
            _symbol: &Symbol,
            _interval: Interval,
            start_ms: TsMs,
            end_ms: TsMs,
            limit: u16,
        ) -> Result<Vec<Candle>, ExchangeError> {
            lock(&self.kline_calls).push((start_ms, end_ms, limit));
            match lock(&self.history).as_ref() {
                Some(h) => Ok(h
                    .iter()
                    .filter(|c| c.open_time_ms >= start_ms && c.open_time_ms < end_ms)
                    .take(usize::from(limit))
                    .cloned()
                    .collect()),
                None => Err(ExchangeError::Network("down".into())),
            }
        }
        async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError> {
            if self.stall_rules.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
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

    fn paper_dca_req(id: &str) -> pb::StartStrategyRequest {
        pb::StartStrategyRequest {
            strategy_id: id.into(),
            kind: pb::StrategyKind::Dca.into(),
            symbol: "BTCUSDT".into(),
            interval: pb::Interval::Interval1m.into(),
            mode: pb::Mode::Paper.into(),
            params_json: r#"{"quote_amount":"100","every_n_candles":1,"max_buys":null,"limit_offset_bps":"10"}"#.into(),
            risk_limits: Some(pb::RiskLimits {
                max_order_quote: "200".into(),
                max_position_quote: "100000".into(),
                max_daily_loss_quote: "500".into(),
                max_drawdown_pct: "50".into(),
                max_open_orders: 3,
            }),
            initial_quote_balance: "1000".into(),
            initial_position: None,
            owned_client_order_ids: vec![],
            day_start_equity: None,
            peak_equity: None,
        }
    }

    /// Staging finding: a live start slower than the API's 5 s deadline was dropped mid-launch
    /// and the strategy stayed `starting` forever (start and stop both refused).
    #[tokio::test]
    async fn start_canceled_mid_launch_becomes_error_and_can_start_again() {
        let md = Arc::new(FakeMd::default());
        md.stall_rules.store(true, Ordering::SeqCst);
        let engine = engine_with(md.clone(), 0, T0);
        let (_, mut events) = engine.bus.subscribe_from("", 0).unwrap();
        let id = "0190a1b2-c3d4-7e5f-8a9b-000000000009";
        let r = tokio::time::timeout(
            Duration::from_millis(100),
            engine.start_strategy(paper_dca_req(id)),
        )
        .await;
        assert!(r.is_err(), "start should still be pending");
        let mut states = Vec::new();
        while let Ok(e) = events.try_recv() {
            if let EventPayload::StrategyStatus { state, message, .. } = e.payload {
                states.push((state, message));
            }
        }
        assert_eq!(states.len(), 2, "{states:?}");
        assert_eq!(states[0].0, StrategyState::Starting);
        assert_eq!(states[1].0, StrategyState::Error);
        assert!(states[1].1.as_deref().unwrap().contains("start canceled"));

        md.stall_rules.store(false, Ordering::SeqCst);
        assert_eq!(
            engine.start_strategy(paper_dca_req(id)).await.unwrap(),
            StrategyState::Running
        );
    }

    #[tokio::test]
    async fn candle_to_submit_records_tick_to_order_and_counters() {
        let config = EngineConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            live_enabled: false,
            fees: FeeSchedule {
                maker_bps: dec!(10),
                taker_bps: dec!(10),
            },
            data_dir: "./data".into(),
            event_buffer: 1000,
            backfill_candles: 0,
            max_tob_age_ms: crate::config::DEFAULT_MAX_TOB_AGE_MS,
            order_ttl_candles: crate::config::DEFAULT_ORDER_TTL_CANDLES,
            venue: Venue::Testnet,
            mainnet_max_at_risk_quote: crate::mainnet::MAINNET_MAX_AT_RISK_QUOTE,
        };
        let md = Arc::new(FakeMd::default());
        let metrics = EngineMetrics::new();
        let engine = Engine::new_with_metrics(
            config,
            md.clone(),
            Arc::new(ManualClock::new(T0)),
            default_factory(Venue::Testnet),
            metrics.clone(),
        );
        let (_, mut events) = engine.bus.subscribe_from("", 0).unwrap();
        let req = pb::StartStrategyRequest {
            strategy_id: "0190a1b2-c3d4-7e5f-8a9b-000000000001".into(),
            kind: pb::StrategyKind::Dca.into(),
            symbol: "BTCUSDT".into(),
            interval: pb::Interval::Interval1m.into(),
            mode: pb::Mode::Paper.into(),
            params_json: r#"{"quote_amount":"100","every_n_candles":1,"max_buys":null,"limit_offset_bps":"10"}"#.into(),
            risk_limits: Some(pb::RiskLimits {
                max_order_quote: "200".into(),
                max_position_quote: "100000".into(),
                max_daily_loss_quote: "500".into(),
                max_drawdown_pct: "50".into(),
                max_open_orders: 3,
            }),
            initial_quote_balance: "1000".into(),
            initial_position: None,
            owned_client_order_ids: vec![],
            day_start_equity: None,
            peak_equity: None,
        };
        assert_eq!(
            engine.start_strategy(req).await.unwrap(),
            StrategyState::Running
        );
        assert_eq!(metrics.strategies_running.get(), 1);
        assert_eq!(metrics.tick_to_order.get_sample_count(), 0);

        md.candle(0, dec!(40000));
        // The first order_update is emitted after submit returned in the strategy task.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let e = tokio::time::timeout_at(deadline, events.recv())
                .await
                .expect("no order_update within 10 s")
                .unwrap();
            match e.payload {
                EventPayload::OrderUpdate(_) => break,
                EventPayload::RiskRejected { reason, .. } => panic!("rejected: {reason}"),
                _ => {}
            }
        }
        assert_eq!(metrics.tick_to_order.get_sample_count(), 1);
        assert!(metrics.orders.with_label_values(&["paper", "new"]).get() >= 1);
        // The paper feed stamps its last market event (market-data-stale alert).
        assert_eq!(
            metrics
                .market_last_event
                .with_label_values(&["public/btcusdt"])
                .get(),
            T0.div_euclid(1000)
        );
        assert_eq!(
            metrics.event_seq.get(),
            i64::try_from(engine.bus.last_seq()).unwrap()
        );

        engine.halt("test").await;
        assert_eq!(metrics.halted.get(), 1);
        assert_eq!(metrics.strategies_running.get(), 0);
        engine.resume("test").await;
        assert_eq!(metrics.halted.get(), 0);
    }

    #[test]
    fn stale_top_of_book_is_detected() {
        let tob = |ts_ms| TopOfBook {
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            bid: makerbook_domain::BookLevel {
                price: dec!(100),
                qty: dec!(1),
            },
            ask: makerbook_domain::BookLevel {
                price: dec!(101),
                qty: dec!(1),
            },
            ts_ms,
        };
        assert_eq!(stale_tob_age(T0, None, 30_000), None);
        assert_eq!(stale_tob_age(T0, Some(&tob(T0 - 30_000)), 30_000), None);
        assert_eq!(
            stale_tob_age(T0, Some(&tob(T0 - 30_001)), 30_000),
            Some(30_001)
        );
    }

    /// Checklist #2/#3: a resting buy is canceled after `order_ttl_candles` candles and the
    /// strategy decides again (DCA re-places at the new close) instead of freezing.
    #[tokio::test]
    async fn resting_order_expires_after_ttl_candles() {
        let md = Arc::new(FakeMd::default());
        let engine = engine_with(md.clone(), 0, T0);
        let (_, mut events) = engine.bus.subscribe_from("", 0).unwrap();
        let mut req = paper_dca_req("0190a1b2-c3d4-7e5f-8a9b-00000000000a");
        // Far below the market: never fills on its own.
        req.params_json = r#"{"quote_amount":"100","every_n_candles":1,"max_buys":null,"limit_offset_bps":"500"}"#.into();
        assert_eq!(
            engine.start_strategy(req).await.unwrap(),
            StrategyState::Running
        );
        for i in 0..7 {
            md.candle(i, dec!(40000));
        }
        // Expect: new (candle 0), canceled (TTL at candle 5), new (re-placed at candle 5).
        use makerbook_domain::OrderStatus as S;
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while seen.len() < 3 {
            let e = tokio::time::timeout_at(deadline, events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out; seen {seen:?}"))
                .unwrap();
            if let EventPayload::OrderUpdate(o) = e.payload {
                seen.push((o.status, o.created_ms));
            }
        }
        let close = |i: i64| T0 + i * MIN + MIN - 1;
        assert_eq!(
            seen,
            vec![
                (S::New, close(0)),
                (S::Canceled, close(0)),
                (S::New, close(5))
            ]
        );
    }

    #[tokio::test]
    async fn backfill_returns_last_n_closed_oldest_first() {
        let md = Arc::new(FakeMd::default());
        // 10 closed bars (0..10) and the forming bar 10; "now" is inside bar 10.
        let mut h: Vec<Candle> = (0..10).map(|i| closed_candle(T0 + i * MIN, true)).collect();
        h.push(closed_candle(T0 + 10 * MIN, false));
        *lock(&md.history) = Some(h);
        let now = T0 + 10 * MIN + 30_000;
        let engine = engine_with(md.clone(), 4, now);
        let got = engine
            .backfill(&Symbol::parse("BTCUSDT").unwrap(), Interval::M1)
            .await;
        let times: Vec<TsMs> = got.iter().map(|c| c.open_time_ms).collect();
        assert_eq!(
            times,
            vec![T0 + 6 * MIN, T0 + 7 * MIN, T0 + 8 * MIN, T0 + 9 * MIN]
        );
        assert!(got.iter().all(|c| c.closed));
        assert_eq!(lock(&md.kline_calls).as_slice(), &[(now - 5 * MIN, now, 5)]);
    }

    #[tokio::test]
    async fn backfill_since_paginates_clamps_and_falls_back() {
        let md = Arc::new(FakeMd::default());
        // 2500 closed 1m bars before "now".
        let now = T0 + 2500 * MIN + 30_000;
        let h: Vec<Candle> = (0..2500)
            .map(|i| closed_candle(T0 + i * MIN, true))
            .collect();
        *lock(&md.history) = Some(h);
        let engine = engine_with(md.clone(), 3, now);
        let btc = Symbol::parse("BTCUSDT").unwrap();
        let got = engine.backfill_since(&btc, Interval::M1, T0).await;
        assert_eq!(got.len(), 2500);
        assert!(got
            .windows(2)
            .all(|w| w[1].open_time_ms == w[0].open_time_ms + MIN));
        let calls = lock(&md.kline_calls).clone();
        assert_eq!(
            calls,
            vec![
                (T0, now, 1000),
                (T0 + 1000 * MIN, now, 1000),
                (T0 + 2000 * MIN, now, 1000)
            ]
        );
        // Start before the 30-day cap is clamped.
        lock(&md.kline_calls).clear();
        let far = now - 40 * 24 * 60 * MIN;
        engine.backfill_since(&btc, Interval::M1, far).await;
        assert_eq!(lock(&md.kline_calls)[0].0, now - 30 * 24 * 60 * MIN);
        // A future start: the plain backfill (last 3 bars).
        let got = engine.backfill_since(&btc, Interval::M1, now + 1).await;
        assert_eq!(got.len(), 3);
        // A failing fetch yields nothing.
        *lock(&md.history) = None;
        assert!(engine
            .backfill_since(&btc, Interval::M1, T0)
            .await
            .is_empty());
    }

    #[tokio::test]
    async fn backfill_limits_request_and_handles_off_and_errors() {
        let md = Arc::new(FakeMd::default());
        *lock(&md.history) = Some(vec![]);
        let btc = Symbol::parse("BTCUSDT").unwrap();
        // max: one request of 1000 klines.
        let e = engine_with(md.clone(), 1000, T0);
        assert!(e.backfill(&btc, Interval::M1).await.is_empty());
        assert_eq!(lock(&md.kline_calls)[0].2, 1000);
        // 0 = off: no request at all.
        let e = engine_with(md.clone(), 0, T0);
        assert!(e.backfill(&btc, Interval::M1).await.is_empty());
        assert_eq!(lock(&md.kline_calls).len(), 1);
        // A failing fetch yields nothing (StreamMarket continues live-only).
        *lock(&md.history) = None;
        let e = engine_with(md.clone(), 5, T0);
        assert!(e.backfill(&btc, Interval::M1).await.is_empty());
    }

    #[tokio::test]
    async fn observed_market_data_reports_lag_and_reconnects() {
        let md = Arc::new(FakeMd::default());
        let metrics = EngineMetrics::new();
        let observed = ObservedMarketData::new(
            md.clone(),
            Arc::new(metrics.clone()),
            Arc::new(ManualClock::new(T0 + 250)),
        );
        let btc = Symbol::parse("BTCUSDT").unwrap();
        let mut s = observed
            .subscribe(&btc, &[StreamKind::Trades])
            .await
            .unwrap();
        let trade = makerbook_domain::Trade {
            symbol: btc.clone(),
            trade_id: 1,
            price: dec!(100),
            qty: dec!(1),
            ts_ms: T0,
            buyer_is_maker: false,
        };
        md.push(Ok(MarketEvent::Trade(trade.clone())));
        md.push(Err(ExchangeError::Disconnected));
        md.push(Ok(MarketEvent::Trade(trade)));
        md.candle(0, dec!(1));
        for _ in 0..4 {
            let _ = s.next().await.unwrap();
        }
        assert_eq!(metrics.ws_lag.get_sample_count(), 2);
        assert!((metrics.ws_lag.get_sample_sum() - 0.5).abs() < 1e-9);
        assert_eq!(
            metrics
                .ws_reconnects
                .with_label_values(&["testnet/btcusdt"])
                .get(),
            1
        );
        assert_eq!(observed.exchange(), "binance");
    }

    #[tokio::test]
    async fn stamped_market_data_records_last_event_per_feed() {
        let md = Arc::new(FakeMd::default());
        let metrics = EngineMetrics::new();
        let clock = Arc::new(ManualClock::new(T0 + 1_500));
        let stamped = StampedMarketData::new(md.clone(), "testnet", metrics.clone(), clock);
        let btc = Symbol::parse("BTCUSDT").unwrap();
        let mut s = stamped
            .subscribe(&btc, &[StreamKind::Trades])
            .await
            .unwrap();
        let gauge = || {
            metrics
                .market_last_event
                .with_label_values(&["testnet/btcusdt"])
                .get()
        };
        md.push(Err(ExchangeError::Disconnected));
        let _ = s.next().await.unwrap();
        assert_eq!(gauge(), 0, "errors are not market events");
        md.candle(0, dec!(1));
        let _ = s.next().await.unwrap();
        assert_eq!(gauge(), (T0 + 1_500).div_euclid(1000));
        assert_eq!(stamped.exchange(), "binance");
    }

    #[tokio::test]
    async fn close_streams_is_idempotent_and_resolves_closed() {
        let engine = engine_with(Arc::new(FakeMd::default()), 0, T0);
        assert!(!engine.is_closing());
        let waiter = tokio::spawn(engine.closed());
        let g = engine.market_stream_guard();
        let g2 = engine.event_stream_guard();
        assert_eq!(engine.open_streams(), (1, 1));
        engine.close_streams();
        engine.close_streams();
        assert!(engine.is_closing());
        waiter.await.unwrap();
        engine.closed().await;
        drop((g, g2));
        assert_eq!(engine.open_streams(), (0, 0));
    }

    #[test]
    fn reject_codes_match_serde_names() {
        for c in [
            RejectCode::Halted,
            RejectCode::Tripped,
            RejectCode::MaxOpenOrders,
            RejectCode::InsufficientPosition,
            RejectCode::InvalidSignal,
            RejectCode::NoMarketData,
            RejectCode::BelowMinimum,
            RejectCode::MaxOrder,
            RejectCode::MaxPosition,
            RejectCode::InsufficientBalance,
            RejectCode::RuleViolation,
            RejectCode::OrderRate,
            RejectCode::PriceBand,
        ] {
            assert_eq!(
                serde_json::to_string(&c).unwrap(),
                format!("\"{}\"", reject_code(c))
            );
        }
    }

    /// Waits for the first event matching `f`.
    async fn wait_for(
        events: &mut broadcast::Receiver<makerbook_domain::EngineEvent>,
        f: impl Fn(&EventPayload) -> bool,
    ) -> EventPayload {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let e = tokio::time::timeout_at(deadline, events.recv())
                .await
                .expect("event within 10 s")
                .unwrap();
            if f(&e.payload) {
                return e.payload;
            }
        }
    }

    fn rejected(p: &EventPayload) -> bool {
        matches!(p, EventPayload::RiskRejected { .. })
    }

    /// Review item 12/23: a strategy restart on the same UTC day keeps counting the day's loss,
    /// and a breach blocks entries but keeps the strategy running (exits allowed), like the
    /// backtest.
    #[tokio::test]
    async fn daily_loss_carries_over_restart_and_breach_keeps_running() {
        let md = Arc::new(FakeMd::default());
        let engine = engine_with(md.clone(), 0, T0);
        let (_, mut events) = engine.bus.subscribe_from("", 0).unwrap();
        let id = "0190a1b2-c3d4-7e5f-8a9b-000000000010";
        let mut req = paper_dca_req(id);
        req.risk_limits.as_mut().unwrap().max_daily_loss_quote = "5".into();
        // Holding 0.1 BTC: equity moves with the close.
        req.initial_position = Some(pb::Position {
            strategy_id: id.into(),
            symbol: "BTCUSDT".into(),
            qty: "0.1".into(),
            avg_entry_price: "40000".into(),
            realized_pnl: "0".into(),
            fees_paid_quote: "0".into(),
            updated_ms: T0,
            other_fees: Default::default(),
        });
        engine.start_strategy(req.clone()).await.unwrap();
        md.candle(0, dec!(39960)); // equity 4996: lost 4 of 5
                                   // The signal is emitted after the mark was taken.
        wait_for(&mut events, |p| matches!(p, EventPayload::Signal(_))).await;
        let sid: StrategyId = id.parse().unwrap();
        engine.stop_strategy(sid, true).await.unwrap();

        // Restart: equity is 5000 again (mark = avg entry) but 4 is already lost today.
        engine.start_strategy(req).await.unwrap();
        md.candle(1, dec!(39980)); // equity 4998: 2 since restart, 6 today > 5
        let p = wait_for(&mut events, |p| {
            matches!(
                p,
                EventPayload::StrategyStatus {
                    message: Some(_),
                    ..
                }
            ) || rejected(p)
        })
        .await;
        let EventPayload::StrategyStatus { state, message, .. } = p else {
            panic!("expected a breach status before any rejection, got {p:?}");
        };
        assert_eq!(state, StrategyState::Running);
        let msg = message.unwrap();
        assert!(
            msg.contains("daily loss 6.0 > max_daily_loss_quote 5"),
            "{msg}"
        );
        assert!(msg.contains("entries blocked, exits allowed"), "{msg}");
        // Still running; the next buy is refused as tripped.
        let p = wait_for(&mut events, rejected).await;
        let EventPayload::RiskRejected { reason, .. } = p else {
            unreachable!()
        };
        assert_eq!(reason, "strategy tripped by risk breach");
        assert!(engine.is_running(sid));
    }

    /// Approved 2026-12-20: after an engine restart (no in-process carry) the API's
    /// day_start_equity and peak_equity restore today's loss and the drawdown peak.
    #[tokio::test]
    async fn start_seeds_day_loss_and_peak_from_request() {
        let id = "0190a1b2-c3d4-7e5f-8a9b-000000000011";
        let holding = || pb::Position {
            strategy_id: id.into(),
            symbol: "BTCUSDT".into(),
            qty: "0.1".into(),
            avg_entry_price: "40000".into(),
            realized_pnl: "0".into(),
            fees_paid_quote: "0".into(),
            updated_ms: T0,
            other_fees: Default::default(),
        };
        let breach_msg = |p: &EventPayload| match p {
            EventPayload::StrategyStatus {
                message: Some(m), ..
            } => Some(m.clone()),
            _ => None,
        };

        // Day loss: 5004 at day start (DB), equity 4998 now → 6 lost today > 5.
        let md = Arc::new(FakeMd::default());
        let engine = engine_with(md.clone(), 0, T0);
        let (_, mut events) = engine.bus.subscribe_from("", 0).unwrap();
        let mut req = paper_dca_req(id);
        req.risk_limits.as_mut().unwrap().max_daily_loss_quote = "5".into();
        req.initial_position = Some(holding());
        req.day_start_equity = Some("5004".into());
        req.peak_equity = Some("5004".into());
        engine.start_strategy(req).await.unwrap();
        md.candle(0, dec!(39980));
        let p = wait_for(&mut events, |p| breach_msg(p).is_some() || rejected(p)).await;
        let msg = breach_msg(&p).expect("breach before any rejection");
        assert!(
            msg.contains("daily loss 6.0 > max_daily_loss_quote 5"),
            "{msg}"
        );

        // Peak: 6500 (DB) → 4998 is a 23% drawdown > 20%.
        let md = Arc::new(FakeMd::default());
        let engine = engine_with(md.clone(), 0, T0);
        let (_, mut events) = engine.bus.subscribe_from("", 0).unwrap();
        let mut req = paper_dca_req(id);
        req.risk_limits.as_mut().unwrap().max_drawdown_pct = "20".into();
        req.initial_position = Some(holding());
        req.peak_equity = Some("6500".into());
        engine.start_strategy(req).await.unwrap();
        md.candle(0, dec!(39980));
        let p = wait_for(&mut events, |p| breach_msg(p).is_some() || rejected(p)).await;
        let msg = breach_msg(&p).expect("breach before any rejection");
        assert!(msg.contains("drawdown"), "{msg}");

        // Invalid values are INVALID_ARGUMENT.
        let md = Arc::new(FakeMd::default());
        let engine = engine_with(md, 0, T0);
        for (d, pk) in [(Some("x"), None), (None, Some("-1"))] {
            let mut req = paper_dca_req(id);
            req.day_start_equity = d.map(Into::into);
            req.peak_equity = pk.map(Into::into);
            let err = engine.start_strategy(req).await.unwrap_err();
            assert_eq!(err.code(), tonic::Code::InvalidArgument);
        }
    }

    fn depth(id: u64, ts_ms: TsMs) -> MarketEvent {
        let lvl = |p: Decimal| makerbook_domain::BookLevel {
            price: p,
            qty: dec!(1),
        };
        MarketEvent::Depth(makerbook_domain::DepthUpdate {
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            first_update_id: id,
            final_update_id: id,
            bids: vec![lvl(dec!(49999))],
            asks: vec![lvl(dec!(50000))],
            ts_ms,
        })
    }

    fn signal_times(events: &mut broadcast::Receiver<makerbook_domain::EngineEvent>) -> Vec<TsMs> {
        let mut out = Vec::new();
        while let Ok(e) = events.try_recv() {
            if let EventPayload::Signal(s) = e.payload {
                out.push(s.ts_ms);
            }
        }
        out
    }

    /// Host suspended across 1m closes, no market-data reconnect seen: the periodic check (by
    /// the wall clock) finds the missed closes, feeds the older ones without orders and decides
    /// the newest once the book is fresh again; the live copy of that close is a duplicate.
    #[tokio::test]
    async fn periodic_check_catches_up_missed_closes_once() {
        let md = Arc::new(FakeMd::default());
        *lock(&md.history) = Some((0..5).map(|i| closed_candle(T0 + i * MIN, true)).collect());
        let clock = Arc::new(ManualClock::new(T0));
        let engine = engine_clock(md.clone(), 0, clock.clone());
        *lock(&engine.gap_check_every) = Duration::from_millis(20);
        let (_, mut events) = engine.bus.subscribe_from("", 0).unwrap();
        engine
            .start_strategy(paper_dca_req("0190a1b2-c3d4-7e5f-8a9b-000000000012"))
            .await
            .unwrap();
        md.push(Ok(depth(1, T0)));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(signal_times(&mut events).is_empty(), "nothing due yet");
        assert!(
            lock(&md.kline_calls).is_empty(),
            "no REST while nothing is due"
        );

        // Wake 20 s after the 5th missed close; the book is 5 min old.
        let now = T0 + 5 * MIN + 20_000;
        clock.set(now);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            signal_times(&mut events).is_empty(),
            "waits for a fresh book"
        );
        let calls = lock(&md.kline_calls).clone();
        assert_eq!(calls[0].0, T0, "fetches from the first missed open");

        md.push(Ok(depth(2, now)));
        let p = wait_for(&mut events, |p| matches!(p, EventPayload::Signal(_))).await;
        let EventPayload::Signal(s) = p else {
            unreachable!()
        };
        assert_eq!(
            s.ts_ms,
            T0 + 5 * MIN - 1,
            "decided on the newest missed close"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(signal_times(&mut events).is_empty(), "exactly one decision");

        // The live feed delivers that close late after all, then nothing is overdue.
        md.candle(4, dec!(1));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            signal_times(&mut events).is_empty(),
            "duplicate close ignored"
        );
    }

    #[test]
    fn elapsed_either_takes_the_wall_clock_across_a_suspend() {
        let at = Instant::now();
        assert!(elapsed_either(at, T0, T0 + 3_600_000) >= Duration::from_secs(3600));
        // Wall clock stepped back: the monotonic time still counts.
        assert!(elapsed_either(at, T0, T0 - 5_000) < Duration::from_secs(1));
    }
}
