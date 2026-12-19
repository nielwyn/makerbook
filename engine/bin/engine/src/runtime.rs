//! Engine runtime: market feeds, paper executors, strategy tasks, kill switch.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use makerbook_domain::{
    Candle, ClientOrderId, Decimal, EventPayload, Fill, Interval, MarketData, Mode, Order,
    Position, RiskLimits, Side, Signal, StrategyId, StrategyKind, StrategyState, Symbol,
    SymbolRules, TopOfBook, TsMs,
};
use makerbook_exec::{Clock, ExecError, ExecEvent, Executor, PaperExecutor};
use makerbook_market::{MarketFeed, MarketFeedHandle};
use makerbook_risk::{KillSwitch, RiskInput, RiskManager};
use makerbook_strategy::{build_strategy, Strategy, StrategyContext};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tonic::Status;

use crate::config::EngineConfig;
use crate::convert::{self, exchange_status};
use crate::credentials::Credentials;
use crate::events::EventBus;
use crate::pb;

/// Halt must finish within 1 s (C4 rule 6); we wait this long for cancels and stops.
const HALT_TIMEOUT: Duration = Duration::from_millis(900);
/// How long StopStrategy waits for the strategy task.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Publishes events stamped with the engine clock.
#[derive(Clone)]
struct Emitter {
    bus: Arc<EventBus>,
    clock: Arc<dyn Clock>,
}

impl Emitter {
    fn emit(&self, payload: EventPayload) -> u64 {
        self.bus.publish(self.clock.now_ms(), payload)
    }

    fn status(&self, strategy_id: StrategyId, state: StrategyState, message: Option<String>) {
        self.emit(EventPayload::StrategyStatus {
            strategy_id,
            state,
            message,
        });
    }
}

/// Feed + paper executor for one (symbol, interval).
pub(crate) struct Market {
    pub(crate) feed: MarketFeedHandle,
    pub(crate) exec: Arc<PaperExecutor>,
    pub(crate) rules: SymbolRules,
}

/// State a strategy task shares with GetStatus.
struct Shared {
    state: StrategyState,
    position: Position,
    open_orders: BTreeMap<ClientOrderId, Order>,
}

struct StopCmd {
    cancel_open: bool,
    reply: oneshot::Sender<u32>,
}

struct StrategyEntry {
    kind: StrategyKind,
    symbol: Symbol,
    mode: Mode,
    shared: Arc<Mutex<Shared>>,
    control: Option<mpsc::Sender<StopCmd>>,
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
    executors: Mutex<Vec<Arc<PaperExecutor>>>,
    rules: tokio::sync::Mutex<BTreeMap<Symbol, SymbolRules>>,
    strategies: Mutex<BTreeMap<StrategyId, StrategyEntry>>,
    halt_lock: tokio::sync::Mutex<()>,
    pub(crate) credentials: Credentials,
}

impl Engine {
    /// Builds the engine (no feeds are started until first use).
    pub fn new(config: EngineConfig, md: Arc<dyn MarketData>, clock: Arc<dyn Clock>) -> Arc<Self> {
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
            executors: Mutex::new(Vec::new()),
            rules: tokio::sync::Mutex::new(BTreeMap::new()),
            strategies: Mutex::new(BTreeMap::new()),
            halt_lock: tokio::sync::Mutex::new(()),
            credentials: Credentials::new(),
        })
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
        let feed = MarketFeed::start(Arc::clone(&self.md), symbol.clone(), interval)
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
        lock(&self.executors).push(Arc::clone(&exec));
        let m = Arc::new(Market { feed, exec, rules });
        markets.insert((symbol.clone(), interval), Arc::clone(&m));
        tracing::info!(%symbol, interval = interval.as_str(), "market started");
        Ok(m)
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
        match mode {
            Mode::Paper => {}
            Mode::Live if !self.config.live_enabled => {
                return Err(Status::failed_precondition(
                    "live mode is disabled (needs --live and MAKERBOOK_LIVE_ENABLED=true)",
                ))
            }
            Mode::Live => return Err(Status::unimplemented("live executor arrives in step 10")),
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
        }));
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

        match self
            .launch(id, strategy, limits, position, quote_balance, &shared)
            .await
        {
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
    async fn launch(
        &self,
        id: StrategyId,
        mut strategy: Box<dyn Strategy>,
        limits: RiskLimits,
        position: Position,
        quote_balance: Decimal,
        shared: &Arc<Mutex<Shared>>,
    ) -> Result<mpsc::Sender<StopCmd>, (StrategyState, Status)> {
        let symbol = strategy.symbol().clone();
        let interval = strategy.interval();
        let fail = |s: Status| (StrategyState::Error, s);
        let market = self.market(&symbol, interval).await.map_err(fail)?;
        // Subscribe before warmup so no live candle or exec event is missed.
        let candles = market.feed.subscribe_candles();
        let exec_rx = market.exec.subscribe();

        let mut last_close = None;
        let warmup = strategy.warmup_candles();
        if warmup > 0 {
            let now = self.clock.now_ms();
            let n = warmup.saturating_add(1);
            let span = interval
                .duration_ms()
                .saturating_mul(i64::try_from(n).unwrap_or(i64::MAX));
            let limit = u16::try_from(n).unwrap_or(u16::MAX);
            let hist = self
                .md
                .klines(&symbol, interval, now.saturating_sub(span), now, limit)
                .await
                .map_err(|e| fail(exchange_status("warmup klines", &e)))?;
            for c in hist.iter().filter(|c| c.closed) {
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
        let risk = RiskManager::new(
            limits,
            self.config.fees.clone(),
            self.kill.clone(),
            equity,
            self.clock.now_ms(),
        )
        .map_err(|e| fail(Status::invalid_argument(e.to_string())))?;

        if self.kill.is_halted() {
            return Err((
                StrategyState::Stopped,
                Status::failed_precondition("engine is halted"),
            ));
        }
        let (control_tx, control_rx) = mpsc::channel(4);
        let em = self.emitter();
        lock(shared).state = StrategyState::Running;
        em.status(id, StrategyState::Running, None);
        let task = StrategyTask {
            id,
            symbol,
            strategy,
            risk,
            position,
            quote_balance,
            open: BTreeMap::new(),
            owned: std::collections::BTreeSet::new(),
            pending_fills: BTreeMap::new(),
            exec: Arc::clone(&market.exec),
            rules: market.rules.clone(),
            tob: market.feed.top_of_book(),
            em,
            shared: Arc::clone(shared),
        };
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
        let canceled = send_stop(&control, cancel_open)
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
        let execs: Vec<Arc<PaperExecutor>> = lock(&self.executors).clone();
        let canceled = Arc::new(AtomicU32::new(0));
        let stopped = Arc::new(AtomicU32::new(0));
        let stops = controls.iter().map(|c| {
            let (canceled, stopped) = (Arc::clone(&canceled), Arc::clone(&stopped));
            async move {
                if let Some(n) = send_stop(c, true).await {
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
        let work = futures_util::future::join(
            futures_util::future::join_all(stops),
            futures_util::future::join_all(cancels),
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

fn is_active(s: StrategyState) -> bool {
    matches!(
        s,
        StrategyState::Starting | StrategyState::Running | StrategyState::Stopping
    )
}

/// Sends a stop command and waits for the reply (canceled order count).
async fn send_stop(control: &mpsc::Sender<StopCmd>, cancel_open: bool) -> Option<u32> {
    let (reply, rx) = oneshot::channel();
    control.send(StopCmd { cancel_open, reply }).await.ok()?;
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
    owned: std::collections::BTreeSet<ClientOrderId>,
    /// Fills waiting for the order_update that follows them.
    pending_fills: BTreeMap<ClientOrderId, Vec<Fill>>,
    exec: Arc<PaperExecutor>,
    rules: SymbolRules,
    tob: watch::Receiver<Option<TopOfBook>>,
    em: Emitter,
    shared: Arc<Mutex<Shared>>,
}

impl StrategyTask {
    async fn run(
        mut self,
        mut control: mpsc::Receiver<StopCmd>,
        mut candles: broadcast::Receiver<Candle>,
        mut exec_rx: broadcast::Receiver<ExecEvent>,
    ) {
        loop {
            tokio::select! {
                biased;
                cmd = control.recv() => {
                    self.stop(cmd, &mut exec_rx).await;
                    return;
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
                        if !self.on_candle(&c, &mut exec_rx).await {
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
            }
        }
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
        // Apply any executor events that happened before this candle.
        self.drain(exec_rx);
        let equity = self.quote_balance + self.position.qty * c.close;
        if let Some(breach) = self.risk.on_mark(equity, c.close_time_ms) {
            self.fail(breach.reason, exec_rx).await;
            return false;
        }
        let tob = self.tob.borrow().clone();
        let ctx = StrategyContext {
            position: &self.position,
            quote_balance: self.quote_balance - self.reserved(),
            top_of_book: tob.as_ref(),
            open_orders: self.open.len(),
        };
        let signals = self.strategy.on_candle(c, &ctx);
        for s in signals {
            self.on_signal(s, c, tob.as_ref()).await;
        }
        self.sync_shared();
        true
    }

    async fn on_signal(&mut self, s: Signal, c: &Candle, tob: Option<&TopOfBook>) {
        self.em.emit(EventPayload::Signal(s.clone()));
        let input = RiskInput {
            signal: &s,
            position: &self.position,
            quote_available: self.quote_balance - self.reserved(),
            open_orders: self.open.len(),
            top_of_book: tob,
            mark_price: c.close,
            rules: &self.rules,
        };
        let req = match self.risk.check(
            &input,
            ClientOrderId::new_random(),
            Mode::Paper,
            c.close_time_ms,
        ) {
            Ok(req) => req,
            Err(rej) => {
                self.reject(s, rej.reason);
                return;
            }
        };
        self.owned.insert(req.client_order_id.clone());
        match self.exec.submit(req).await {
            Ok(order) => {
                if order.status.is_open() {
                    self.open.insert(order.client_order_id.clone(), order);
                }
            }
            Err(e) => {
                let reason = match e {
                    ExecError::Halted => "trading halted".to_string(),
                    other => format!("executor: {other}"),
                };
                self.reject(s, reason);
            }
        }
    }

    fn reject(&self, signal: Signal, reason: String) {
        tracing::info!(strategy_id = %self.id, %reason, "signal rejected");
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
        for state in [StrategyState::Stopping, StrategyState::Stopped] {
            lock(&self.shared).state = state;
            self.em.status(self.id, state, None);
        }
        self.sync_shared();
        tracing::info!(strategy_id = %self.id, canceled, "strategy stopped");
        if let Some(c) = cmd {
            let _ = c.reply.send(canceled);
        }
    }

    async fn fail(&mut self, reason: String, exec_rx: &mut broadcast::Receiver<ExecEvent>) {
        tracing::warn!(strategy_id = %self.id, %reason, "strategy error");
        lock(&self.shared).state = StrategyState::Error;
        self.em.status(self.id, StrategyState::Error, Some(reason));
        self.cancel_open(exec_rx).await;
        self.sync_shared();
    }
}
