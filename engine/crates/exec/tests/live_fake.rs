//! LiveExecutor against a scripted in-memory Exchange (no network).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use makerbook_domain::{
    Balance, BookSnapshot, Candle, ClientOrderId, Exchange, ExchangeError, Fill, Interval,
    Liquidity, MarketData, MarketStream, Mode, Order, OrderRequest, OrderStatus, OrderType, Side,
    StrategyId, StreamKind, Symbol, SymbolRules, TimeInForce, TsMs,
};
use makerbook_exec::{ExecError, ExecEvent, Executor, LiveExecutor, ManualClock};
use makerbook_risk::KillSwitch;
use rust_decimal_macros::dec;
use tokio::sync::broadcast;

const T0: TsMs = 1_704_067_200_000;

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").unwrap()
}

fn rules() -> SymbolRules {
    SymbolRules::new(btc(), dec!(0.01), dec!(0.00001), dec!(0.00001), dec!(5)).unwrap()
}

#[derive(Default)]
struct State {
    orders: BTreeMap<ClientOrderId, Order>,
    fills: Vec<Fill>,
    places: usize,
    cancels: usize,
    next_id: u64,
    /// Orders the exchange has but does not show (get_order NotFound, not listed): an
    /// in-flight or not-yet-visible order.
    hidden: std::collections::BTreeSet<ClientOrderId>,
    /// Errors returned (front first) by the next place_order calls after storing the order
    /// (the outcome is unknown to the caller but the order exists).
    place_errors_after_store: Vec<ExchangeError>,
    /// Errors returned (front first) by the next cancels.
    cancel_errors: Vec<ExchangeError>,
    /// Errors returned (front first) by the next place_order calls, order not stored.
    place_errors_before_store: Vec<ExchangeError>,
}

#[derive(Default)]
struct FakeExchange {
    s: Mutex<State>,
    /// When set, place_order waits for one notification before the order lands.
    place_gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

impl FakeExchange {
    fn order(&self, id: &ClientOrderId) -> Order {
        self.s.lock().unwrap().orders[id].clone()
    }

    /// Fills `qty` of `id` on the "exchange" (not reported to the executor).
    fn fill(
        &self,
        id: &ClientOrderId,
        trade_id: u64,
        qty: rust_decimal::Decimal,
        ts: TsMs,
    ) -> (Order, Fill) {
        let mut s = self.s.lock().unwrap();
        let o = s.orders.get_mut(id).unwrap();
        o.filled_qty += qty;
        o.status = if o.filled_qty == o.qty {
            OrderStatus::Filled
        } else {
            OrderStatus::PartiallyFilled
        };
        o.avg_fill_price = o.price;
        o.updated_ms = ts;
        let f = Fill {
            fill_id: trade_id.to_string(),
            client_order_id: id.clone(),
            strategy_id: None,
            symbol: o.symbol.clone(),
            side: o.side,
            price: o.price.unwrap(),
            qty,
            fee: dec!(0.01),
            fee_asset: "USDT".into(),
            liquidity: Liquidity::Maker,
            mode: Mode::Live,
            ts_ms: ts,
        };
        let o = o.clone();
        s.fills.push(f.clone());
        (o, f)
    }
}

#[async_trait::async_trait]
impl MarketData for FakeExchange {
    fn exchange(&self) -> &'static str {
        "binance"
    }
    async fn subscribe(&self, _: &Symbol, _: &[StreamKind]) -> Result<MarketStream, ExchangeError> {
        Err(ExchangeError::Unsupported("fake"))
    }
    async fn depth_snapshot(&self, _: &Symbol, _: u16) -> Result<BookSnapshot, ExchangeError> {
        Err(ExchangeError::Unsupported("fake"))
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
        Ok(rules())
    }
}

#[async_trait::async_trait]
impl Exchange for FakeExchange {
    async fn place_order(&self, req: &OrderRequest) -> Result<Order, ExchangeError> {
        let gate = self.place_gate.lock().unwrap().clone();
        if let Some(g) = gate {
            g.notified().await;
        }
        let mut s = self.s.lock().unwrap();
        if !s.place_errors_before_store.is_empty() {
            return Err(s.place_errors_before_store.remove(0));
        }
        s.places += 1;
        s.next_id += 1;
        let o = Order {
            client_order_id: req.client_order_id.clone(),
            exchange_order_id: Some(s.next_id.to_string()),
            strategy_id: None,
            symbol: req.symbol.clone(),
            side: req.side,
            order_type: req.order_type,
            time_in_force: req.time_in_force,
            price: req.price,
            qty: req.qty,
            filled_qty: dec!(0),
            avg_fill_price: None,
            status: OrderStatus::New,
            mode: Mode::Live,
            reject_reason: None,
            created_ms: req.ts_ms,
            updated_ms: req.ts_ms,
        };
        s.orders.insert(o.client_order_id.clone(), o.clone());
        if !s.place_errors_after_store.is_empty() {
            return Err(s.place_errors_after_store.remove(0));
        }
        Ok(o)
    }
    async fn cancel_order(&self, _: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError> {
        let mut s = self.s.lock().unwrap();
        s.cancels += 1;
        if !s.cancel_errors.is_empty() {
            return Err(s.cancel_errors.remove(0));
        }
        let hidden = s.hidden.contains(id);
        match s.orders.get_mut(id).filter(|_| !hidden) {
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
        let s = self.s.lock().unwrap();
        s.orders
            .get(id)
            .filter(|_| !s.hidden.contains(id))
            .cloned()
            .ok_or_else(|| ExchangeError::NotFound(id.as_str().into()))
    }
    async fn open_orders(&self, _: &Symbol) -> Result<Vec<Order>, ExchangeError> {
        let s = self.s.lock().unwrap();
        Ok(s.orders
            .values()
            .filter(|o| o.status.is_open() && !s.hidden.contains(&o.client_order_id))
            .cloned()
            .collect())
    }
    async fn my_fills(&self, _: &Symbol, since_ms: TsMs) -> Result<Vec<Fill>, ExchangeError> {
        Ok(self
            .s
            .lock()
            .unwrap()
            .fills
            .iter()
            .filter(|f| f.ts_ms >= since_ms)
            .cloned()
            .collect())
    }
    async fn balances(&self) -> Result<Vec<Balance>, ExchangeError> {
        Ok(vec![])
    }
}

fn req(n: u32, price: rust_decimal::Decimal) -> OrderRequest {
    OrderRequest {
        client_order_id: ClientOrderId::parse(&format!("mb{n:032}")).unwrap(),
        strategy_id: None,
        symbol: btc(),
        side: Side::Buy,
        order_type: OrderType::LimitMaker,
        time_in_force: TimeInForce::Gtc,
        qty: dec!(0.002),
        price: Some(price),
        mode: Mode::Live,
        ts_ms: T0,
    }
}

async fn start(ex: Arc<FakeExchange>, kill: KillSwitch) -> Arc<LiveExecutor> {
    start_with_clock(ex, kill, Arc::new(ManualClock::new(T0))).await
}

async fn start_with_clock(
    ex: Arc<FakeExchange>,
    kill: KillSwitch,
    clock: Arc<ManualClock>,
) -> Arc<LiveExecutor> {
    LiveExecutor::start(ex, btc(), rules(), kill, clock, T0 - 1)
        .await
        .unwrap()
}

fn drain(rx: &mut broadcast::Receiver<ExecEvent>) -> Vec<ExecEvent> {
    let mut v = Vec::new();
    while let Ok(e) = rx.try_recv() {
        v.push(e);
    }
    v
}

fn shape(evs: &[ExecEvent]) -> Vec<String> {
    evs.iter()
        .map(|e| match e {
            ExecEvent::OrderUpdate(o) => format!("order:{}", o.status),
            ExecEvent::Fill(f) => format!("fill:{}", f.fill_id),
        })
        .collect()
}

#[tokio::test]
async fn submit_then_stream_fill_emits_c4_order() {
    let ex = Arc::new(FakeExchange::default());
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;
    assert_eq!(live.mode(), Mode::Live);
    assert_eq!(live.symbol(), &btc());
    let mut rx = live.subscribe();
    let r = req(1, dec!(40000));
    let o = live.submit(r.clone()).await.unwrap();
    assert_eq!(o.status, OrderStatus::New);
    assert_eq!(o.exchange_order_id.as_deref(), Some("1"));
    // Idempotent: same id again → no second place_order.
    assert_eq!(
        live.submit(r.clone()).await.unwrap().status,
        OrderStatus::New
    );
    assert_eq!(ex.s.lock().unwrap().places, 1);

    let (remote, fill) = ex.fill(&r.client_order_id, 77, dec!(0.002), T0 + 5);
    live.on_execution(&remote, Some(&fill));
    // Duplicate report → nothing.
    live.on_execution(&remote, Some(&fill));
    let evs = drain(&mut rx);
    assert_eq!(shape(&evs), vec!["order:new", "fill:77", "order:filled"]);
    match &evs[1] {
        ExecEvent::Fill(f) => assert_eq!(f.mode, Mode::Live),
        other => panic!("{other:?}"),
    }
    assert!(live.open_orders().await.unwrap().is_empty());
    live.shutdown().await;
}

#[tokio::test]
async fn reconcile_emits_missed_fill_once() {
    let ex = Arc::new(FakeExchange::default());
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;
    let r = req(2, dec!(40000));
    live.submit(r.clone()).await.unwrap();
    let mut rx = live.subscribe();
    // Partial fill the stream never delivered.
    ex.fill(&r.client_order_id, 90, dec!(0.001), T0 + 10);
    assert_eq!(live.reconcile().await.unwrap(), 1);
    assert_eq!(
        shape(&drain(&mut rx)),
        vec!["fill:90", "order:partially_filled"]
    );
    assert_eq!(live.reconcile().await.unwrap(), 0);
    assert!(drain(&mut rx).is_empty());

    // Canceled on the exchange behind our back → reconcile picks it up via get_order.
    {
        let mut s = ex.s.lock().unwrap();
        s.orders.get_mut(&r.client_order_id).unwrap().status = OrderStatus::Canceled;
    }
    assert_eq!(live.reconcile().await.unwrap(), 1);
    assert_eq!(shape(&drain(&mut rx)), vec!["order:canceled"]);
}

#[tokio::test]
async fn start_reconciles_existing_open_orders() {
    let ex = Arc::new(FakeExchange::default());
    ex.place_order(&req(3, dec!(41000))).await.unwrap();
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;
    let open = live.open_orders().await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].status, OrderStatus::New);
}

#[tokio::test]
async fn halted_submit_and_invalid_orders() {
    let ex = Arc::new(FakeExchange::default());
    let kill = KillSwitch::new();
    let live = start(Arc::clone(&ex), kill.clone()).await;
    kill.halt();
    assert_eq!(
        live.submit(req(4, dec!(40000))).await.unwrap_err(),
        ExecError::Halted
    );
    kill.resume();
    // Off-grid price → rejected locally, never sent.
    let o = live.submit(req(5, dec!(40000.001))).await.unwrap();
    assert_eq!(o.status, OrderStatus::Rejected);
    let mut paper = req(6, dec!(40000));
    paper.mode = Mode::Paper;
    assert_eq!(
        live.submit(paper).await.unwrap().status,
        OrderStatus::Rejected
    );
    assert_eq!(ex.s.lock().unwrap().places, 0);
}

#[tokio::test]
async fn cancel_and_cancel_all() {
    let ex = Arc::new(FakeExchange::default());
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;
    for n in 10..13 {
        live.submit(req(n, dec!(40000))).await.unwrap();
    }
    let first = req(10, dec!(40000)).client_order_id;
    let c = live.cancel(&btc(), &first).await.unwrap();
    assert_eq!(c.status, OrderStatus::Canceled);
    assert!(matches!(
        live.cancel(&btc(), &first).await,
        Err(ExecError::NotOpen(_))
    ));
    let unknown = ClientOrderId::parse("nope").unwrap();
    assert!(matches!(
        live.cancel(&btc(), &unknown).await,
        Err(ExecError::UnknownOrder(_))
    ));

    let mut rx = live.subscribe();
    let all = live.cancel_all().await.unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|o| o.status == OrderStatus::Canceled));
    assert_eq!(
        shape(&drain(&mut rx)),
        vec!["order:canceled", "order:canceled"]
    );
    assert!(live.open_orders().await.unwrap().is_empty());
    assert_eq!(ex.order(&first).status, OrderStatus::Canceled);
    assert!(live.cancel_all().await.unwrap().is_empty());
}

fn strategy(n: u32) -> StrategyId {
    format!("0190a1b2-c3d4-7e5f-8a9b-{n:012x}").parse().unwrap()
}

fn owner_of(e: &ExecEvent) -> Option<StrategyId> {
    match e {
        ExecEvent::OrderUpdate(o) => o.strategy_id,
        ExecEvent::Fill(f) => f.strategy_id,
    }
}

/// Engine restart: orders placed by a strategy before the restart are only known to the
/// exchange (strategy_id None). Once the strategy registers them, every event carries it.
#[tokio::test]
async fn owned_orders_after_restart_carry_their_strategy_once() {
    let ex = Arc::new(FakeExchange::default());
    let s1 = strategy(1);
    let (open_a, part_b, gone_c, other_u) = (
        req(20, dec!(40000)),
        req(21, dec!(40000)),
        req(22, dec!(40000)),
        req(23, dec!(40000)),
    );
    for r in [&open_a, &part_b, &gone_c, &other_u] {
        ex.place_order(r).await.unwrap();
    }
    // While the engine was down: B partially filled, C canceled.
    ex.fill(&part_b.client_order_id, 500, dec!(0.001), T0 + 1);
    ex.s.lock()
        .unwrap()
        .orders
        .get_mut(&gone_c.client_order_id)
        .unwrap()
        .status = OrderStatus::Canceled;

    // Restart: the first reconcile sees A, B, U as unowned.
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;
    assert!(live
        .open_orders()
        .await
        .unwrap()
        .iter()
        .all(|o| o.strategy_id.is_none()));

    let mut rx = live.subscribe();
    let unknown = ClientOrderId::parse("never-placed").unwrap();
    live.set_owned(
        s1,
        vec![
            open_a.client_order_id.clone(),
            part_b.client_order_id.clone(),
            gone_c.client_order_id.clone(),
            unknown.clone(),
        ],
    );
    // Replay of what was seen while unowned: A's state; B's fill, then B's state.
    let replay = drain(&mut rx);
    assert_eq!(
        shape(&replay),
        vec!["order:new", "fill:500", "order:partially_filled"]
    );
    assert!(replay.iter().all(|e| owner_of(e) == Some(s1)));

    // Reconcile looks up C (never seen) and drops the unknown id; nothing is repeated.
    assert_eq!(live.reconcile().await.unwrap(), 1);
    let evs = drain(&mut rx);
    assert_eq!(shape(&evs), vec!["order:canceled"]);
    assert_eq!(owner_of(&evs[0]), Some(s1));
    assert_eq!(live.reconcile().await.unwrap(), 0);
    assert!(drain(&mut rx).is_empty());

    // Registering again (same or another strategy) changes nothing.
    live.set_owned(s1, vec![open_a.client_order_id.clone()]);
    live.set_owned(strategy(2), vec![open_a.client_order_id.clone()]);
    assert!(drain(&mut rx).is_empty());

    // Later changes carry the owner; the unowned order keeps today's behaviour.
    let (remote, fill) = ex.fill(&open_a.client_order_id, 501, dec!(0.002), T0 + 2);
    live.on_execution(&remote, Some(&fill));
    let (remote_u, fill_u) = ex.fill(&other_u.client_order_id, 502, dec!(0.002), T0 + 3);
    live.on_execution(&remote_u, Some(&fill_u));
    let evs = drain(&mut rx);
    assert_eq!(
        shape(&evs),
        vec!["fill:501", "order:filled", "fill:502", "order:filled"]
    );
    assert_eq!(
        evs.iter().map(owner_of).collect::<Vec<_>>(),
        vec![Some(s1), Some(s1), None, None]
    );
    let open = live.open_orders().await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].client_order_id, part_b.client_order_id);
    assert_eq!(open[0].strategy_id, Some(s1));
    live.shutdown().await;
}

#[tokio::test]
async fn owned_before_first_sight_is_attributed_on_arrival() {
    let ex = Arc::new(FakeExchange::default());
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;
    let mut rx = live.subscribe();
    let r = req(30, dec!(40000));
    live.set_owned(strategy(3), vec![r.client_order_id.clone()]);
    assert!(drain(&mut rx).is_empty());
    // Placed elsewhere (e.g. by the previous engine run) and first seen on reconcile.
    ex.place_order(&r).await.unwrap();
    assert_eq!(live.reconcile().await.unwrap(), 1);
    let evs = drain(&mut rx);
    assert_eq!(shape(&evs), vec!["order:new"]);
    assert_eq!(owner_of(&evs[0]), Some(strategy(3)));
    live.stop_background();
}

#[tokio::test]
async fn unowned_lists_leftover_orders_with_their_fills_until_claimed() {
    let ex = Arc::new(FakeExchange::default());
    let (a, b) = (req(30, dec!(40000)), req(31, dec!(40000)));
    ex.place_order(&a).await.unwrap();
    ex.place_order(&b).await.unwrap();
    // B partially filled while no engine was running.
    ex.fill(&b.client_order_id, 600, dec!(0.001), T0 + 1);
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;

    let u = live.unowned();
    assert_eq!(u.len(), 2);
    assert_eq!(u[0].0.client_order_id, a.client_order_id);
    assert!(u[0].1.is_empty());
    assert_eq!(u[1].0.client_order_id, b.client_order_id);
    assert_eq!(u[1].0.status, OrderStatus::PartiallyFilled);
    assert_eq!(
        u[1].1
            .iter()
            .map(|f| f.fill_id.as_str())
            .collect::<Vec<_>>(),
        vec!["600"]
    );
    assert!(u
        .iter()
        .all(|(o, fs)| o.strategy_id.is_none() && fs.iter().all(|f| f.strategy_id.is_none())));

    // Claimed orders leave the list.
    live.set_owned(strategy(1), vec![b.client_order_id.clone()]);
    let u = live.unowned();
    assert_eq!(u.len(), 1);
    assert_eq!(u[0].0.client_order_id, a.client_order_id);
    live.shutdown().await;
}

// ------------------------------------------------- regressions (docs/review checklist #2/#6/#7/#9/#12)

/// Was `bug_unknown_outcome_written_off_then_fill_dropped` (checklist #6): one NotFound
/// after an unknown-outcome submit wrote the order off, and its later fill was dropped.
/// Now: written off only after 3 misses over >= 30 s, and a later fill reopens it and applies.
#[tokio::test]
async fn unknown_outcome_written_off_only_after_misses_then_fill_applied() {
    let ex = Arc::new(FakeExchange::default());
    let clock = Arc::new(ManualClock::new(T0));
    let live = start_with_clock(Arc::clone(&ex), KillSwitch::new(), Arc::clone(&clock)).await;
    let r = req(40, dec!(40000));
    {
        let mut s = ex.s.lock().unwrap();
        s.hidden.insert(r.client_order_id.clone());
        s.place_errors_after_store.push(ExchangeError::Timeout);
    }
    assert!(matches!(
        live.submit(r.clone()).await,
        Err(ExecError::Exchange(ExchangeError::Timeout))
    ));
    // Three quick misses: not enough time has passed.
    for _ in 0..3 {
        live.reconcile().await.unwrap();
    }
    let open = live.open_orders().await.unwrap();
    assert_eq!(open.len(), 1, "written off before 30 s");
    assert_eq!(open[0].status, OrderStatus::PendingNew);
    clock.advance(31_000);
    live.reconcile().await.unwrap();
    assert!(
        live.open_orders().await.unwrap().is_empty(),
        "not written off after 4 misses / 31 s"
    );

    // The order existed after all and fills: the fill is applied, the order reopened.
    let mut rx = live.subscribe();
    ex.s.lock().unwrap().hidden.clear();
    let (remote, fill) = ex.fill(&r.client_order_id, 700, dec!(0.001), T0 + 40_000);
    live.on_execution(&remote, Some(&fill));
    assert_eq!(
        shape(&drain(&mut rx)),
        vec!["order:new", "fill:700", "order:partially_filled"]
    );
    let open = live.open_orders().await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].filled_qty, dec!(0.001));
    live.shutdown().await;
}

/// A written-off order whose fill only shows up in myTrades is reopened by reconcile too.
#[tokio::test]
async fn written_off_order_fill_from_reconcile_is_applied() {
    let ex = Arc::new(FakeExchange::default());
    let clock = Arc::new(ManualClock::new(T0));
    let live = start_with_clock(Arc::clone(&ex), KillSwitch::new(), Arc::clone(&clock)).await;
    let r = req(41, dec!(40000));
    {
        let mut s = ex.s.lock().unwrap();
        s.hidden.insert(r.client_order_id.clone());
        s.place_errors_after_store
            .push(ExchangeError::Network("http 503".into()));
    }
    assert!(live.submit(r.clone()).await.is_err());
    for _ in 0..3 {
        live.reconcile().await.unwrap();
        clock.advance(15_000);
    }
    assert!(live.open_orders().await.unwrap().is_empty());
    ex.s.lock().unwrap().hidden.clear();
    let mut rx = live.subscribe();
    ex.fill(&r.client_order_id, 701, dec!(0.002), T0 + 50_000);
    live.reconcile().await.unwrap();
    assert_eq!(
        shape(&drain(&mut rx)),
        vec!["order:new", "fill:701", "order:filled"]
    );
    live.shutdown().await;
}

/// Was `bug_vanished_order_stays_open_forever` (checklist #6): a New order the exchange no
/// longer knows (e.g. testnet reset) stayed open locally forever, freezing its strategy.
#[tokio::test]
async fn vanished_order_is_closed_after_repeated_misses() {
    let ex = Arc::new(FakeExchange::default());
    let clock = Arc::new(ManualClock::new(T0));
    let live = start_with_clock(Arc::clone(&ex), KillSwitch::new(), Arc::clone(&clock)).await;
    let r = req(42, dec!(40000));
    live.submit(r.clone()).await.unwrap();
    ex.s.lock().unwrap().orders.remove(&r.client_order_id);
    let mut rx = live.subscribe();
    for _ in 0..5 {
        live.reconcile().await.unwrap();
        clock.advance(20_000);
    }
    assert!(live.open_orders().await.unwrap().is_empty());
    let evs = drain(&mut rx);
    assert_eq!(shape(&evs), vec!["order:expired"]);
    match &evs[0] {
        ExecEvent::OrderUpdate(o) => {
            assert_eq!(o.reject_reason.as_deref(), Some("vanished from exchange"))
        }
        other => panic!("{other:?}"),
    }
    live.shutdown().await;
}

/// A sighting resets the miss count (an order that is listed again is never written off).
#[tokio::test]
async fn sighting_resets_misses() {
    let ex = Arc::new(FakeExchange::default());
    let clock = Arc::new(ManualClock::new(T0));
    let live = start_with_clock(Arc::clone(&ex), KillSwitch::new(), Arc::clone(&clock)).await;
    let r = req(43, dec!(40000));
    live.submit(r.clone()).await.unwrap();
    for i in 0..6 {
        let hide = i % 3 != 2;
        {
            let mut s = ex.s.lock().unwrap();
            if hide {
                s.hidden.insert(r.client_order_id.clone());
            } else {
                s.hidden.clear();
            }
        }
        live.reconcile().await.unwrap();
        clock.advance(20_000);
    }
    assert_eq!(live.open_orders().await.unwrap().len(), 1);
    live.shutdown().await;
}

/// Was `verify_ops_halt_cancel_under_rate_limit_leaves_order_open` (checklist #7/#12): a 429
/// on the halt cancel was dropped and nothing retried it. Now the cancel is retried after
/// Retry-After (the order is still counted as canceled by halt meanwhile).
#[tokio::test(start_paused = true)]
async fn halt_cancel_rate_limited_is_retried() {
    let ex = Arc::new(FakeExchange::default());
    let kill = KillSwitch::new();
    let live = start(Arc::clone(&ex), kill.clone()).await;
    let r = req(50, dec!(40000));
    live.submit(r.clone()).await.unwrap();
    ex.s.lock()
        .unwrap()
        .cancel_errors
        .push(ExchangeError::RateLimited {
            retry_after_ms: Some(1_000),
        });
    kill.halt();
    let counted = live.cancel_all().await.unwrap();
    assert_eq!(counted.len(), 1, "unconfirmed cancel is still counted");
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(ex.order(&r.client_order_id).status, OrderStatus::Canceled);
    assert_eq!(ex.s.lock().unwrap().cancels, 2);
    assert!(live.open_orders().await.unwrap().is_empty());
    live.shutdown().await;
}

/// Was `verify_ops_halt_cancel_minus_1021_silently_skipped` (checklist #9/#12): a -1021 on
/// the halt cancel was classified "already gone". Now it is retried.
#[tokio::test(start_paused = true)]
async fn halt_cancel_minus_1021_is_not_gone() {
    let ex = Arc::new(FakeExchange::default());
    let kill = KillSwitch::new();
    let live = start(Arc::clone(&ex), kill.clone()).await;
    let r = req(51, dec!(40000));
    live.submit(r.clone()).await.unwrap();
    ex.s.lock()
        .unwrap()
        .cancel_errors
        .push(ExchangeError::Rejected {
            code: -1021,
            message: "Timestamp for this request is outside of the recvWindow.".into(),
        });
    kill.halt();
    let out = live.cancel_all().await.unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].status, OrderStatus::Canceled);
    assert_eq!(ex.order(&r.client_order_id).status, OrderStatus::Canceled);
    // A non-transient code is reported, not retried and not "gone".
    let r2 = req(52, dec!(40000));
    kill.resume();
    live.submit(r2.clone()).await.unwrap();
    ex.s.lock()
        .unwrap()
        .cancel_errors
        .push(ExchangeError::Rejected {
            code: -1100,
            message: "Illegal characters found in a parameter.".into(),
        });
    assert!(matches!(
        live.cancel(&btc(), &r2.client_order_id).await,
        Err(ExecError::Exchange(ExchangeError::Rejected {
            code: -1100,
            ..
        }))
    ));
    assert_eq!(live.open_orders().await.unwrap().len(), 1);
    live.shutdown().await;
}

/// While halted every reconcile (and the 10 s halted sweep) cancels what is still open,
/// even when every earlier cancel failed.
#[tokio::test(start_paused = true)]
async fn reconcile_while_halted_cancels_open_orders() {
    let ex = Arc::new(FakeExchange::default());
    let kill = KillSwitch::new();
    let live = start(Arc::clone(&ex), kill.clone()).await;
    let r = req(53, dec!(40000));
    live.submit(r.clone()).await.unwrap();
    {
        let mut s = ex.s.lock().unwrap();
        for _ in 0..4 {
            s.cancel_errors.push(ExchangeError::Timeout);
        }
    }
    kill.halt();
    live.cancel_all().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert_eq!(
        ex.order(&r.client_order_id).status,
        OrderStatus::New,
        "4 failures exhaust the retries"
    );
    // Nobody calls anything: the halted sweep picks it up within 10 s.
    tokio::time::sleep(std::time::Duration::from_secs(11)).await;
    assert_eq!(ex.order(&r.client_order_id).status, OrderStatus::Canceled);
    assert!(live.open_orders().await.unwrap().is_empty());
    live.shutdown().await;
}

/// Was `bug_order_in_flight_survives_halt` (checklist #2/#12): a submit in flight when halt
/// ran landed as NEW after its cancel found nothing, and stayed open. Now the submit cancels
/// it as soon as it lands.
#[tokio::test]
async fn order_in_flight_does_not_survive_halt() {
    let ex = Arc::new(FakeExchange::default());
    let kill = KillSwitch::new();
    let live = start(Arc::clone(&ex), kill.clone()).await;
    let gate = Arc::new(tokio::sync::Notify::new());
    *ex.place_gate.lock().unwrap() = Some(Arc::clone(&gate));
    let r = req(54, dec!(40000));
    let submit = {
        let live = Arc::clone(&live);
        let r = r.clone();
        tokio::spawn(async move { live.submit(r).await })
    };
    while live.open_orders().await.unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    kill.halt();
    // The cancel reaches the exchange before the order does.
    assert!(live.cancel_all().await.unwrap().is_empty());
    gate.notify_one();
    let landed = submit.await.unwrap().unwrap();
    assert_eq!(landed.status, OrderStatus::Canceled);
    assert_eq!(ex.order(&r.client_order_id).status, OrderStatus::Canceled);
    assert!(live.open_orders().await.unwrap().is_empty());
    live.shutdown().await;
}

fn tob_at(price: rust_decimal::Decimal) -> makerbook_domain::TopOfBook {
    makerbook_domain::TopOfBook {
        symbol: btc(),
        bid: makerbook_domain::BookLevel {
            price,
            qty: dec!(1),
        },
        ask: makerbook_domain::BookLevel {
            price: price + dec!(0.01),
            qty: dec!(1),
        },
        ts_ms: T0,
    }
}

/// Was `precheck_gaps_max_qty_and_market_notional` (checklist #1): a 100000 BTC limit order
/// and a 0.4 USDT market order were both sent. Now every relevant filter, the market notional
/// and the symbol status are checked before sending.
#[tokio::test]
async fn precheck_enforces_filters_market_notional_and_status() {
    let ex = Arc::new(FakeExchange::default());
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;
    let (_tob_tx, tob_rx) = tokio::sync::watch::channel(Some(tob_at(dec!(40000))));
    live.set_reference(tob_rx);
    let market = |n: u32, qty| {
        let mut r = req(n, dec!(1));
        r.order_type = OrderType::Market;
        r.side = Side::Sell;
        r.price = None;
        r.qty = qty;
        r
    };
    // No filters yet: the market min notional is still checked against the touch.
    let o = live.submit(market(60, dec!(0.00001))).await.unwrap();
    assert_eq!(o.status, OrderStatus::Rejected);
    assert!(o.reject_reason.unwrap().contains("min notional"));

    let mut f = makerbook_domain::SymbolFilters {
        status: "TRADING".into(),
        max_qty: Some(dec!(9000)),
        market_max_qty: Some(dec!(105)),
        min_notional: Some(dec!(5)),
        apply_min_to_market: true,
        max_notional: Some(dec!(9000000)),
        bid_multiplier_up: Some(dec!(5)),
        bid_multiplier_down: Some(dec!(0.2)),
        ask_multiplier_up: Some(dec!(5)),
        ask_multiplier_down: Some(dec!(0.2)),
        max_num_orders: Some(2),
        ..Default::default()
    };
    live.set_filters(Some(f.clone()));
    let mut huge = req(61, dec!(40000));
    huge.qty = dec!(100000);
    for (r, why) in [
        (huge, "max qty"),
        (market(62, dec!(0.00001)), "min notional"),
        (market(63, dec!(200)), "market max qty"),
        (req(64, dec!(300000)), "percent-price"),
    ] {
        let o = live.submit(r).await.unwrap();
        assert_eq!(o.status, OrderStatus::Rejected, "{why}");
        assert!(
            o.reject_reason.as_deref().unwrap().contains(why),
            "{why}: {:?}",
            o.reject_reason
        );
    }
    assert_eq!(ex.s.lock().unwrap().places, 0);
    // Normal orders go out, up to MAX_NUM_ORDERS open.
    assert_eq!(
        live.submit(req(65, dec!(40000))).await.unwrap().status,
        OrderStatus::New
    );
    assert_eq!(
        live.submit(req(66, dec!(40000))).await.unwrap().status,
        OrderStatus::New
    );
    let o = live.submit(req(67, dec!(40000))).await.unwrap();
    assert!(o.reject_reason.unwrap().contains("open orders"));
    assert_eq!(ex.s.lock().unwrap().places, 2);
    // Not TRADING (HALT/BREAK): refused; cancels still work.
    f.status = "BREAK".into();
    live.set_filters(Some(f));
    let o = live.submit(market(68, dec!(0.001))).await.unwrap();
    assert!(o.reject_reason.unwrap().contains("BREAK"));
    assert_eq!(ex.s.lock().unwrap().places, 2);
    assert_eq!(live.cancel_all().await.unwrap().len(), 2);
    live.shutdown().await;
}

/// A -1013 filter reject marks the rules stale; set_rules clears it.
#[tokio::test]
async fn filter_reject_marks_rules_stale() {
    let ex = Arc::new(FakeExchange::default());
    let live = start(Arc::clone(&ex), KillSwitch::new()).await;
    assert!(!live.rules_stale());
    ex.s.lock()
        .unwrap()
        .place_errors_before_store
        .push(ExchangeError::Rejected {
            code: -1013,
            message: "Filter failure: PRICE_FILTER".into(),
        });
    let o = live.submit(req(70, dec!(40000))).await.unwrap();
    assert_eq!(o.status, OrderStatus::Rejected);
    assert!(live.rules_stale());
    let mut r = rules();
    r.tick_size = dec!(0.1);
    live.set_rules(r.clone());
    assert!(!live.rules_stale());
    assert_eq!(live.rules(), r);
    // The new tick applies at once.
    let o = live.submit(req(71, dec!(40000.05))).await.unwrap();
    assert_eq!(o.status, OrderStatus::Rejected);
    live.shutdown().await;
}
