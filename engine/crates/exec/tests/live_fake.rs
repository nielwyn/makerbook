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
}

#[derive(Default)]
struct FakeExchange {
    s: Mutex<State>,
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
        let mut s = self.s.lock().unwrap();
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
        Ok(o)
    }
    async fn cancel_order(&self, _: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError> {
        let mut s = self.s.lock().unwrap();
        s.cancels += 1;
        match s.orders.get_mut(id) {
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
        self.s
            .lock()
            .unwrap()
            .orders
            .get(id)
            .cloned()
            .ok_or_else(|| ExchangeError::NotFound(id.as_str().into()))
    }
    async fn open_orders(&self, _: &Symbol) -> Result<Vec<Order>, ExchangeError> {
        Ok(self
            .s
            .lock()
            .unwrap()
            .orders
            .values()
            .filter(|o| o.status.is_open())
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
    LiveExecutor::start(
        ex,
        btc(),
        rules(),
        kill,
        Arc::new(ManualClock::new(T0)),
        T0 - 1,
    )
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
