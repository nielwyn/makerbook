//! Regression tests for review items 8, 15 and 23 (docs/review/checklist.md):
//! paper vs backtest fill parity, gap-through passive entries, the breach policy and
//! fee dust re-entry.

use std::sync::Arc;

use makerbook_backtest::{
    default_rules, run_backtest, run_backtest_with_strategy, sim_order, BacktestRequest, SimOutcome,
};
use makerbook_domain::{
    BookLevel, Candle, ClientOrderId, Decimal, FeeSchedule, Fill, Interval, Liquidity, Mode, Order,
    OrderRequest, OrderStatus, OrderType, Position, Price, RiskLimits, Side, Signal, SignalSize,
    StrategyId, StrategyKind, Symbol, TimeInForce, TopOfBook, Trade, Urgency,
};
use makerbook_domain::{EmaCrossRsiParams, Qty};
use makerbook_exec::{ExecEvent, Executor, ManualClock, PaperExecutor};
use makerbook_risk::{strategy_view, KillSwitch};
use makerbook_strategy::{EmaCrossRsi, Strategy, StrategyContext};
use rust_decimal_macros::dec;
use tokio::sync::{broadcast, watch};

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").expect("valid")
}

fn sid() -> StrategyId {
    "01234567-89ab-cdef-0123-456789abcdef"
        .parse()
        .expect("uuid")
}

fn m1(i: i64, o: Price, h: Price, l: Price, c: Price) -> Candle {
    Candle {
        symbol: btc(),
        interval: Interval::M1,
        open_time_ms: i * 60_000,
        close_time_ms: i * 60_000 + 59_999,
        open: o,
        high: h,
        low: l,
        close: c,
        volume: dec!(1),
        quote_volume: dec!(100),
        trades: 1,
        closed: true,
    }
}

fn fees() -> FeeSchedule {
    FeeSchedule {
        maker_bps: dec!(10),
        taker_bps: dec!(10),
    }
}

fn req(kind: StrategyKind, params: &str, n: i64, limits: RiskLimits) -> BacktestRequest {
    BacktestRequest {
        run_id: sid(),
        kind,
        symbol: btc(),
        interval: Interval::M1,
        params_json: params.into(),
        risk_limits: limits,
        start_ms: 0,
        end_ms: n * 60_000,
        initial_quote: dec!(1000),
        fees: fees(),
        slippage_bps: dec!(5),
        rules: default_rules(btc()),
        guards: Default::default(),
    }
}

fn loose() -> RiskLimits {
    RiskLimits {
        max_order_quote: dec!(100),
        max_position_quote: dec!(10000),
        max_daily_loss_quote: dec!(1000),
        max_drawdown_pct: dec!(50),
        max_open_orders: 3,
    }
}

fn resting(side: Side, limit: Price) -> Order {
    Order {
        client_order_id: ClientOrderId::parse("o1").expect("id"),
        exchange_order_id: None,
        strategy_id: None,
        symbol: btc(),
        side,
        order_type: OrderType::LimitMaker,
        time_in_force: TimeInForce::Gtc,
        price: Some(limit),
        qty: dec!(0.1),
        filled_qty: dec!(0),
        avg_fill_price: None,
        status: OrderStatus::New,
        mode: Mode::Backtest,
        reject_reason: None,
        created_ms: 59_999,
        updated_ms: 59_999,
    }
}

/// Paper fill (price, liquidity) of a LimitMaker placed against `book` and then fed the
/// candle's prices as trades (open, then the extremes, then close).
async fn paper_fill(
    side: Side,
    limit: Price,
    book: (Price, Price),
    next: &Candle,
) -> Option<(Price, Liquidity)> {
    let rules = default_rules(btc());
    let tob = TopOfBook {
        symbol: btc(),
        bid: BookLevel {
            price: book.0,
            qty: dec!(1),
        },
        ask: BookLevel {
            price: book.1,
            qty: dec!(1),
        },
        ts_ms: 0,
    };
    let (_tob_tx, tob_rx) = watch::channel(Some(tob));
    let (trades_tx, trades_rx) = broadcast::channel(16);
    let exec = PaperExecutor::start(
        rules,
        fees(),
        tob_rx,
        trades_rx,
        KillSwitch::new(),
        Arc::new(ManualClock::new(1)),
    );
    let mut events = exec.subscribe();
    let order = exec
        .submit(OrderRequest {
            client_order_id: ClientOrderId::parse("p1").expect("id"),
            strategy_id: None,
            symbol: btc(),
            side,
            order_type: OrderType::LimitMaker,
            time_in_force: TimeInForce::Gtc,
            qty: dec!(0.1),
            price: Some(limit),
            mode: Mode::Paper,
            ts_ms: 0,
        })
        .await
        .expect("submit");
    assert_eq!(order.status, OrderStatus::New);
    for (i, px) in [next.open, next.low, next.high, next.close]
        .into_iter()
        .enumerate()
    {
        trades_tx
            .send(Trade {
                symbol: btc(),
                trade_id: i as u64,
                price: px,
                qty: dec!(1),
                ts_ms: 0,
                buyer_is_maker: false,
            })
            .expect("send");
    }
    // current_thread runtime: once the queue is empty the paper task has handled every trade.
    while !trades_tx.is_empty() {
        tokio::task::yield_now().await;
    }
    tokio::task::yield_now().await;
    let mut fill = None;
    while let Ok(ev) = events.try_recv() {
        if let ExecEvent::Fill(f) = ev {
            fill = Some((f.price, f.liquidity));
        }
    }
    exec.shutdown().await;
    fill
}

/// Item 15: paper and backtest agree on passive orders placed at the touch, including a
/// gap-through next open (the backtest used to drop those).
#[tokio::test]
async fn paper_and_backtest_fill_passive_orders_alike() {
    let rules = default_rules(btc());
    // Placed at the close-candle synthetic book (bid 99.99 / ask 100.01).
    let book = (dec!(99.99), dec!(100.01));
    let cases = [
        // (side, limit, next candle)
        (
            Side::Buy,
            dec!(99.99),
            m1(1, dec!(99.50), dec!(99.80), dec!(99.40), dec!(99.60)),
        ), // gap down
        (
            Side::Buy,
            dec!(99.99),
            m1(1, dec!(100.00), dec!(100.50), dec!(99.95), dec!(100.20)),
        ), // through
        (
            Side::Buy,
            dec!(99.99),
            m1(1, dec!(100.00), dec!(100.50), dec!(99.99), dec!(100.20)),
        ), // touch only
        (
            Side::Buy,
            dec!(99.99),
            m1(1, dec!(100.10), dec!(100.50), dec!(100.05), dec!(100.20)),
        ), // away
        (
            Side::Sell,
            dec!(100.01),
            m1(1, dec!(100.50), dec!(100.80), dec!(100.40), dec!(100.60)),
        ), // gap up
        (
            Side::Sell,
            dec!(100.01),
            m1(1, dec!(100.00), dec!(100.01), dec!(99.50), dec!(99.80)),
        ), // touch only
    ];
    for (side, limit, next) in cases {
        let bt = match sim_order(&resting(side, limit), &next, true, dec!(5), &rules) {
            SimOutcome::Fill { price, liquidity } => Some((price, liquidity)),
            SimOutcome::Rest => None,
            SimOutcome::Expire { reason } => panic!("backtest expired {side} {limit}: {reason}"),
        };
        let paper = paper_fill(side, limit, book, &next).await;
        assert_eq!(bt, paper, "{side} {limit} on {next:?}");
    }
}

/// Item 15 end to end: DCA posts at the close (offset 0) and the price gaps down at every
/// next open. Each entry rests and fills at its limit.
#[test]
fn gap_down_entries_fill_in_backtest() {
    let mut candles = Vec::new();
    let mut p = dec!(100);
    for i in 0..10 {
        candles.push(m1(i, p, p + dec!(0.2), p - dec!(0.6), p - dec!(0.5)));
        p -= dec!(0.7);
    }
    let r = req(
        StrategyKind::Dca,
        r#"{"quote_amount":"25","every_n_candles":1,"max_buys":null,"limit_offset_bps":"0"}"#,
        10,
        loose(),
    );
    let rep = run_backtest(&r, &candles, &mut |_| {}, &|| false).expect("run");
    // Signals on candles 0..=8 fill on the next one; the last has no next candle.
    assert_eq!(rep.fills.len(), 9, "{:?}", rep.fills);
    for f in &rep.fills {
        assert_eq!(f.liquidity, Liquidity::Maker);
        assert_eq!(f.side, Side::Buy);
    }
    assert_eq!(rep.fills[0].price, dec!(99.5));
}

/// Test strategy: market buy on candle 0, deep passive buy on candle 1, close on candle 4.
struct Scripted {
    n: usize,
}

impl Strategy for Scripted {
    fn id(&self) -> StrategyId {
        sid()
    }
    fn kind(&self) -> StrategyKind {
        StrategyKind::Dca
    }
    fn symbol(&self) -> &Symbol {
        static SYM: std::sync::OnceLock<Symbol> = std::sync::OnceLock::new();
        SYM.get_or_init(btc)
    }
    fn interval(&self) -> Interval {
        Interval::M1
    }
    fn warmup_candles(&self) -> usize {
        0
    }
    fn on_candle(&mut self, c: &Candle, _ctx: &StrategyContext<'_>) -> Vec<Signal> {
        let i = self.n;
        self.n += 1;
        let sig = |side, size, urgency, limit_price| Signal {
            strategy_id: sid(),
            symbol: btc(),
            side,
            size,
            limit_price,
            urgency,
            reason: format!("step {i}"),
            ts_ms: c.close_time_ms,
        };
        match i {
            0 => vec![sig(
                Side::Buy,
                SignalSize::QuoteAmount(dec!(100)),
                Urgency::Urgent,
                None,
            )],
            1 => vec![sig(
                Side::Buy,
                SignalSize::QuoteAmount(dec!(50)),
                Urgency::Passive,
                Some(dec!(97)),
            )],
            4 => vec![sig(
                Side::Sell,
                SignalSize::ClosePosition,
                Urgency::Urgent,
                None,
            )],
            _ => Vec::new(),
        }
    }
}

/// Item 23: on a breach the backtest stops new entries (the resting buy is canceled, so a
/// later trade-through does not fill it) but still lets the strategy exit, as paper/live do.
#[test]
fn breach_stops_entries_and_allows_exit() {
    let candles = vec![
        m1(0, dec!(100), dec!(100.1), dec!(99.9), dec!(100)),
        m1(1, dec!(100), dec!(100.1), dec!(99.9), dec!(100)), // market buy fills at open
        m1(2, dec!(100), dec!(100), dec!(98), dec!(98)),      // -2: breach at close
        m1(3, dec!(98), dec!(98), dec!(96), dec!(96.5)),      // trades through 97
        m1(4, dec!(96.5), dec!(97), dec!(96), dec!(96.5)),
        m1(5, dec!(96.5), dec!(97), dec!(96), dec!(96.5)), // close fills here
    ];
    let mut limits = loose();
    limits.max_drawdown_pct = dec!(0.1);
    let r = req(StrategyKind::Dca, "{}", 6, limits);
    let rep =
        run_backtest_with_strategy(&r, &mut Scripted { n: 0 }, &candles, &mut |_| {}, &|| false)
            .expect("run");
    let sides: Vec<Side> = rep.fills.iter().map(|f| f.side).collect();
    assert_eq!(sides, vec![Side::Buy, Side::Sell], "{:?}", rep.fills);
    assert_eq!(rep.fills[1].ts_ms, 5 * 60_000);
}

fn ema_params() -> EmaCrossRsiParams {
    EmaCrossRsiParams {
        fast_period: 3,
        slow_period: 6,
        rsi_period: 4,
        rsi_buy_max: dec!(99),
        rsi_sell_min: dec!(100),
        quote_amount: dec!(100),
    }
}

/// 30 candles down, 20 up, 20 down.
fn rise_then_fall() -> Vec<Decimal> {
    let mut p = dec!(1000);
    let mut out = Vec::new();
    for i in 0..70 {
        p += if (30..50).contains(&i) {
            dec!(10)
        } else {
            dec!(-5)
        };
        out.push(p);
    }
    out
}

fn live_fill(side: Side, qty: Qty, fee: Decimal, asset: &str) -> Fill {
    Fill {
        fill_id: "1".into(),
        client_order_id: ClientOrderId::parse("mb1").expect("id"),
        strategy_id: None,
        symbol: btc(),
        side,
        price: dec!(1000),
        qty,
        fee,
        fee_asset: asset.into(),
        liquidity: Liquidity::Maker,
        mode: Mode::Live,
        ts_ms: 1,
    }
}

/// Item 8: a live BTC buy fee leaves sub-step dust after a step-rounded close. With the
/// dust shown as flat the strategy re-enters on every cycle, like a clean exit.
#[test]
fn btc_fee_dust_does_not_block_reentry() {
    let rules = default_rules(btc());
    let run = |btc_fee: bool| -> usize {
        let mut s = EmaCrossRsi::new(sid(), btc(), Interval::H1, ema_params()).expect("ema");
        let mut pos = Position::flat(sid(), btc(), 0);
        let mut buys = 0;
        let closes: Vec<Decimal> = rise_then_fall()
            .into_iter()
            .chain(rise_then_fall())
            .chain(rise_then_fall())
            .collect();
        for (i, c) in closes.iter().enumerate() {
            let k = Candle {
                interval: Interval::H1,
                open_time_ms: i as i64 * 3_600_000,
                close_time_ms: i as i64 * 3_600_000 + 3_599_999,
                ..m1(0, *c, *c, *c, *c)
            };
            let view = strategy_view(&pos, &rules, *c);
            let ctx = StrategyContext {
                position: &view,
                quote_balance: dec!(1000),
                top_of_book: None,
                open_orders: 0,
            };
            for sig in s.on_candle(&k, &ctx) {
                match sig.side {
                    Side::Buy => {
                        buys += 1;
                        let q = dec!(0.00123);
                        let f = if btc_fee {
                            live_fill(Side::Buy, q, q / dec!(1000), "BTC")
                        } else {
                            live_fill(Side::Buy, q, dec!(0.00123), "USDT")
                        };
                        pos.apply_fill(&f).expect("buy");
                    }
                    Side::Sell => {
                        // Risk sells what the step allows; dust below it stays.
                        let q = rules.round_qty(pos.qty);
                        assert!(
                            q > Decimal::ZERO,
                            "strategy sold untradable dust {}",
                            pos.qty
                        );
                        pos.apply_fill(&live_fill(Side::Sell, q, dec!(0.1), "USDT"))
                            .expect("sell");
                    }
                }
            }
        }
        buys
    };
    let clean = run(false);
    let dust = run(true);
    assert!(clean >= 3, "clean buys {clean}");
    assert_eq!(dust, clean);
}
