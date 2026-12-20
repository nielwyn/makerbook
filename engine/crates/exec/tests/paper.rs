//! PaperExecutor integration tests: channel-driven book/trades, ManualClock.

use std::sync::Arc;
use std::time::{Duration, Instant};

use makerbook_domain::{
    BookLevel, ClientOrderId, Decimal, FeeSchedule, Liquidity, Mode, Order, OrderRequest,
    OrderStatus, OrderType, Price, Qty, Side, Symbol, SymbolRules, TimeInForce, TopOfBook, Trade,
};
use makerbook_exec::{ExecError, ExecEvent, Executor, ManualClock, PaperExecutor};
use makerbook_risk::KillSwitch;
use rust_decimal_macros::dec;
use tokio::sync::{broadcast, watch};

const T0: i64 = 1_700_000_000_000;

fn sym() -> Symbol {
    Symbol::parse("BTCUSDT").unwrap()
}

fn tob(bid: Price, ask: Price) -> TopOfBook {
    TopOfBook {
        symbol: sym(),
        bid: BookLevel {
            price: bid,
            qty: dec!(1),
        },
        ask: BookLevel {
            price: ask,
            qty: dec!(1),
        },
        ts_ms: T0,
    }
}

fn trade(id: u64, price: Price) -> Trade {
    Trade {
        symbol: sym(),
        trade_id: id,
        price,
        qty: dec!(0.5),
        ts_ms: T0,
        buyer_is_maker: false,
    }
}

fn req(
    id: &str,
    side: Side,
    order_type: OrderType,
    tif: TimeInForce,
    qty: Qty,
    price: Option<Price>,
) -> OrderRequest {
    OrderRequest {
        client_order_id: ClientOrderId::parse(id).unwrap(),
        strategy_id: None,
        symbol: sym(),
        side,
        order_type,
        time_in_force: tif,
        qty,
        price,
        mode: Mode::Paper,
        ts_ms: T0,
    }
}

fn market(id: &str, side: Side) -> OrderRequest {
    req(
        id,
        side,
        OrderType::Market,
        TimeInForce::Gtc,
        dec!(0.1),
        None,
    )
}

fn maker(id: &str, side: Side, price: Price) -> OrderRequest {
    req(
        id,
        side,
        OrderType::LimitMaker,
        TimeInForce::Gtc,
        dec!(0.1),
        Some(price),
    )
}

fn limit(id: &str, side: Side, tif: TimeInForce, price: Price) -> OrderRequest {
    req(id, side, OrderType::Limit, tif, dec!(0.1), Some(price))
}

struct H {
    exec: Arc<PaperExecutor>,
    tob_tx: watch::Sender<Option<TopOfBook>>,
    trades_tx: broadcast::Sender<Trade>,
    kill: KillSwitch,
    clock: Arc<ManualClock>,
    events: broadcast::Receiver<ExecEvent>,
}

impl H {
    fn new(initial: Option<TopOfBook>) -> Self {
        let rules =
            SymbolRules::new(sym(), dec!(0.01), dec!(0.00001), dec!(0.00001), dec!(5)).unwrap();
        let fees = FeeSchedule {
            maker_bps: dec!(7.5),
            taker_bps: dec!(10),
        };
        let (tob_tx, tob_rx) = watch::channel(initial);
        let (trades_tx, trades_rx) = broadcast::channel(64);
        let kill = KillSwitch::new();
        let clock = Arc::new(ManualClock::new(T0 + 1));
        let exec =
            PaperExecutor::start(rules, fees, tob_rx, trades_rx, kill.clone(), clock.clone());
        let events = exec.subscribe();
        H {
            exec,
            tob_tx,
            trades_tx,
            kill,
            clock,
            events,
        }
    }

    fn std() -> Self {
        Self::new(Some(tob(dec!(100.00), dec!(100.10))))
    }

    async fn next(&mut self) -> ExecEvent {
        tokio::time::timeout(Duration::from_secs(5), self.events.recv())
            .await
            .expect("event within 5s")
            .expect("event channel open")
    }

    /// Events already emitted (synchronously, during submit/cancel).
    fn drain(&mut self) -> Vec<ExecEvent> {
        let mut v = Vec::new();
        while let Ok(e) = self.events.try_recv() {
            v.push(e);
        }
        v
    }
}

fn update(e: &ExecEvent) -> &Order {
    match e {
        ExecEvent::OrderUpdate(o) => o,
        other => panic!("expected order update, got {other:?}"),
    }
}

fn statuses(evs: &[ExecEvent]) -> Vec<String> {
    evs.iter()
        .map(|e| match e {
            ExecEvent::OrderUpdate(o) => o.status.as_str().to_string(),
            ExecEvent::Fill(f) => format!("fill:{}", f.client_order_id.as_str()),
        })
        .collect()
}

#[tokio::test]
async fn mode_is_paper() {
    let h = H::std();
    assert_eq!(h.exec.mode(), Mode::Paper);
    h.exec.shutdown().await;
}

#[tokio::test]
async fn market_buy_fills_at_ask_with_taker_fee() {
    let mut h = H::std();
    let o = h.exec.submit(market("m1", Side::Buy)).await.unwrap();
    assert_eq!(o.status, OrderStatus::Filled);
    assert_eq!(o.filled_qty, dec!(0.1));
    assert_eq!(o.avg_fill_price, Some(dec!(100.10)));
    let evs = h.drain();
    assert_eq!(statuses(&evs), ["new", "fill:m1", "filled"]);
    let ExecEvent::Fill(f) = &evs[1] else {
        panic!("fill")
    };
    assert_eq!(f.price, dec!(100.10));
    assert_eq!(f.qty, dec!(0.1));
    // Buy fee in the base asset (live Binance spot default): 0.1 * 10 / 10000
    assert_eq!(f.fee, dec!(0.0001));
    assert_eq!(f.fee_asset, "BTC");
    assert_eq!(f.liquidity, Liquidity::Taker);
    assert_eq!(f.fill_id, "1");
    assert_eq!(f.mode, Mode::Paper);
    assert_eq!(f.ts_ms, T0 + 1);
    h.exec.shutdown().await;
}

#[tokio::test]
async fn market_sell_fills_at_bid() {
    let mut h = H::std();
    let o = h.exec.submit(market("m2", Side::Sell)).await.unwrap();
    assert_eq!(o.status, OrderStatus::Filled);
    assert_eq!(o.avg_fill_price, Some(dec!(100.00)));
    let evs = h.drain();
    let ExecEvent::Fill(f) = &evs[1] else {
        panic!("fill")
    };
    // Sell fee in the quote asset.
    assert_eq!(f.fee, dec!(0.01));
    assert_eq!(f.fee_asset, "USDT");
    h.exec.shutdown().await;
}

#[tokio::test]
async fn market_without_book_rejected() {
    let mut h = H::new(None);
    let o = h.exec.submit(market("m3", Side::Buy)).await.unwrap();
    assert_eq!(o.status, OrderStatus::Rejected);
    assert_eq!(o.reject_reason.as_deref(), Some("no market data"));
    assert_eq!(statuses(&h.drain()), ["rejected"]);
    h.exec.shutdown().await;
}

#[tokio::test]
async fn limit_maker_rejected_on_cross() {
    let mut h = H::std();
    let b = h
        .exec
        .submit(maker("lm1", Side::Buy, dec!(100.10)))
        .await
        .unwrap();
    assert_eq!(b.status, OrderStatus::Rejected);
    assert_eq!(b.reject_reason.as_deref(), Some("would immediately match"));
    let s = h
        .exec
        .submit(maker("lm2", Side::Sell, dec!(100.00)))
        .await
        .unwrap();
    assert_eq!(s.status, OrderStatus::Rejected);
    assert_eq!(statuses(&h.drain()), ["rejected", "rejected"]);
    h.exec.shutdown().await;
}

#[tokio::test]
async fn rule_violation_rejected() {
    let mut h = H::std();
    let mut r = maker("bad", Side::Buy, dec!(99));
    r.qty = dec!(0.000001); // off step grid
    let o = h.exec.submit(r).await.unwrap();
    assert_eq!(o.status, OrderStatus::Rejected);
    assert!(o.reject_reason.unwrap().contains("step size"));
    assert_eq!(statuses(&h.drain()), ["rejected"]);
    h.exec.shutdown().await;
}

#[tokio::test]
async fn resting_buy_fills_only_on_trade_strictly_below() {
    let mut h = H::std();
    let a = h
        .exec
        .submit(maker("a", Side::Buy, dec!(100.00)))
        .await
        .unwrap();
    assert_eq!(a.status, OrderStatus::New);
    let b = h
        .exec
        .submit(maker("b", Side::Sell, dec!(100.20)))
        .await
        .unwrap();
    assert_eq!(b.status, OrderStatus::New);
    assert_eq!(statuses(&h.drain()), ["new", "new"]);

    // Equal to a's limit: no fill. Then a trade through b; if the first trade had filled a,
    // a's fill would arrive first.
    h.trades_tx.send(trade(1, dec!(100.00))).unwrap();
    h.trades_tx.send(trade(2, dec!(100.30))).unwrap();
    let ExecEvent::Fill(fb) = h.next().await else {
        panic!("expected fill of b")
    };
    assert_eq!(fb.client_order_id.as_str(), "b");
    assert_eq!(fb.price, dec!(100.20));
    assert_eq!(fb.liquidity, Liquidity::Maker);
    assert_eq!(update(&h.next().await).status, OrderStatus::Filled);

    h.clock.set(T0 + 50);
    h.trades_tx.send(trade(3, dec!(99.99))).unwrap();
    let ExecEvent::Fill(fa) = h.next().await else {
        panic!("expected fill of a")
    };
    assert_eq!(fa.client_order_id.as_str(), "a");
    assert_eq!(fa.price, dec!(100.00)); // own limit, not the trade price
    assert_eq!(fa.fee, dec!(0.000075)); // base: 0.1 * 7.5 / 10000
    assert_eq!(fa.fee_asset, "BTC");
    assert_eq!(fa.ts_ms, T0 + 50);
    let ua = update(&h.next().await).clone();
    assert_eq!(ua.status, OrderStatus::Filled);
    assert_eq!(ua.updated_ms, T0 + 50);
    assert!(h.exec.open_orders().await.unwrap().is_empty());
    h.exec.shutdown().await;
}

#[tokio::test]
async fn resting_orders_fill_when_book_moves_strictly_through() {
    let mut h = H::std();
    h.exec
        .submit(maker("a", Side::Buy, dec!(100.05)))
        .await
        .unwrap();
    h.exec
        .submit(maker("b", Side::Sell, dec!(100.20)))
        .await
        .unwrap();
    h.drain();
    // ask == a's limit: no fill.
    h.tob_tx
        .send(Some(tob(dec!(100.00), dec!(100.05))))
        .unwrap();
    // bid strictly above b's limit: b fills.
    h.tob_tx
        .send(Some(tob(dec!(100.21), dec!(100.25))))
        .unwrap();
    let ExecEvent::Fill(fb) = h.next().await else {
        panic!("fill b")
    };
    assert_eq!(fb.client_order_id.as_str(), "b");
    assert_eq!(fb.price, dec!(100.20));
    h.next().await;
    // ask strictly below a's limit: a fills at its limit.
    h.tob_tx.send(Some(tob(dec!(99.90), dec!(100.04)))).unwrap();
    let ExecEvent::Fill(fa) = h.next().await else {
        panic!("fill a")
    };
    assert_eq!(fa.client_order_id.as_str(), "a");
    assert_eq!(fa.price, dec!(100.05));
    assert_eq!(fa.liquidity, Liquidity::Maker);
    h.exec.shutdown().await;
}

#[tokio::test]
async fn limit_orders_ioc_and_gtc() {
    let mut h = H::std();
    let ioc = h
        .exec
        .submit(limit("i1", Side::Buy, TimeInForce::Ioc, dec!(100.00)))
        .await
        .unwrap();
    assert_eq!(ioc.status, OrderStatus::Expired);
    assert_eq!(statuses(&h.drain()), ["new", "expired"]);

    let fok = h
        .exec
        .submit(limit("f1", Side::Sell, TimeInForce::Fok, dec!(100.05)))
        .await
        .unwrap();
    assert_eq!(fok.status, OrderStatus::Expired);
    h.drain();

    let ioc_fill = h
        .exec
        .submit(limit("i2", Side::Buy, TimeInForce::Ioc, dec!(100.50)))
        .await
        .unwrap();
    assert_eq!(ioc_fill.status, OrderStatus::Filled);
    assert_eq!(ioc_fill.avg_fill_price, Some(dec!(100.10))); // price improvement
    h.drain();

    let gtc_take = h
        .exec
        .submit(limit("g1", Side::Sell, TimeInForce::Gtc, dec!(99.00)))
        .await
        .unwrap();
    assert_eq!(gtc_take.status, OrderStatus::Filled);
    assert_eq!(gtc_take.avg_fill_price, Some(dec!(100.00)));
    let evs = h.drain();
    assert_eq!(statuses(&evs), ["new", "fill:g1", "filled"]);
    let ExecEvent::Fill(f) = &evs[1] else {
        panic!("fill")
    };
    assert_eq!(f.liquidity, Liquidity::Taker);

    let gtc_rest = h
        .exec
        .submit(limit("g2", Side::Buy, TimeInForce::Gtc, dec!(99.00)))
        .await
        .unwrap();
    assert_eq!(gtc_rest.status, OrderStatus::New);
    h.exec.shutdown().await;
}

#[tokio::test]
async fn submit_is_idempotent() {
    let mut h = H::std();
    let first = h
        .exec
        .submit(maker("dup", Side::Buy, dec!(99)))
        .await
        .unwrap();
    h.drain();
    let mut again = maker("dup", Side::Sell, dec!(101));
    again.qty = dec!(5);
    let second = h.exec.submit(again).await.unwrap();
    assert_eq!(first, second);
    assert!(h.drain().is_empty());
    assert_eq!(h.exec.open_orders().await.unwrap().len(), 1);
    h.exec.shutdown().await;
}

#[tokio::test]
async fn cancel_and_cancel_all() {
    let mut h = H::std();
    for (i, p) in [dec!(99.00), dec!(98.00), dec!(97.00)].iter().enumerate() {
        h.exec
            .submit(maker(&format!("c{i}"), Side::Buy, *p))
            .await
            .unwrap();
    }
    h.drain();
    let id = ClientOrderId::parse("c0").unwrap();
    h.clock.advance(10);
    let c = h.exec.cancel(&sym(), &id).await.unwrap();
    assert_eq!(c.status, OrderStatus::Canceled);
    assert_eq!(c.updated_ms, T0 + 11);
    assert_eq!(statuses(&h.drain()), ["canceled"]);
    assert_eq!(
        h.exec.cancel(&sym(), &id).await,
        Err(ExecError::NotOpen("c0".into()))
    );
    let unknown = ClientOrderId::parse("nope").unwrap();
    assert_eq!(
        h.exec.cancel(&sym(), &unknown).await,
        Err(ExecError::UnknownOrder("nope".into()))
    );
    let eth = Symbol::parse("ETHUSDT").unwrap();
    let c1 = ClientOrderId::parse("c1").unwrap();
    assert!(matches!(
        h.exec.cancel(&eth, &c1).await,
        Err(ExecError::UnknownOrder(_))
    ));

    let all = h.exec.cancel_all().await.unwrap();
    let ids: Vec<&str> = all.iter().map(|o| o.client_order_id.as_str()).collect();
    assert_eq!(ids, ["c1", "c2"]);
    assert!(all.iter().all(|o| o.status == OrderStatus::Canceled));
    assert_eq!(statuses(&h.drain()), ["canceled", "canceled"]);
    assert!(h.exec.open_orders().await.unwrap().is_empty());
    assert!(h.exec.cancel_all().await.unwrap().is_empty());
    h.exec.shutdown().await;
}

#[tokio::test]
async fn halted_submit_errors_and_cancel_all_still_works() {
    let mut h = H::std();
    h.exec
        .submit(maker("r1", Side::Buy, dec!(99)))
        .await
        .unwrap();
    h.drain();
    h.kill.halt();
    assert_eq!(
        h.exec.submit(maker("r2", Side::Buy, dec!(99))).await,
        Err(ExecError::Halted)
    );
    assert!(h.drain().is_empty());
    assert_eq!(h.exec.cancel_all().await.unwrap().len(), 1);
    h.kill.resume();
    assert_eq!(
        h.exec
            .submit(maker("r2", Side::Buy, dec!(99)))
            .await
            .unwrap()
            .status,
        OrderStatus::New
    );
    h.exec.shutdown().await;
}

#[tokio::test]
async fn cancel_all_1000_orders_under_100ms() {
    let h = H::std();
    for i in 0..1000 {
        let o = h
            .exec
            .submit(maker(&format!("o{i}"), Side::Buy, dec!(99)))
            .await
            .unwrap();
        assert_eq!(o.status, OrderStatus::New);
    }
    let start = Instant::now(); // test-only wall clock, for the latency bound
    let canceled = h.exec.cancel_all().await.unwrap();
    let elapsed = start.elapsed();
    assert_eq!(canceled.len(), 1000);
    assert!(elapsed < Duration::from_millis(100), "took {elapsed:?}");
    h.exec.shutdown().await;
}

#[tokio::test]
async fn shutdown_stops_background_task() {
    let h = H::std();
    h.exec
        .submit(maker("s1", Side::Buy, dec!(100.00)))
        .await
        .unwrap();
    h.exec.shutdown().await;
    h.exec.shutdown().await; // idempotent
    let _ = h.trades_tx.send(trade(1, dec!(1)));
    tokio::task::yield_now().await;
    let open = h.exec.open_orders().await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].filled_qty, Decimal::ZERO);
}
