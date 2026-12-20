//! Paper executor: simulates one symbol's orders against the live top of book and trades.
//!
//! Fill model: every fill is the full remaining quantity. Takers fill at the opposite best
//! price; resting orders (makers) fill at their own limit price once a trade prints strictly
//! through it or the opposite best price moves strictly through it. Fees come from the
//! [`FeeSchedule`] and are charged like live Binance spot without BNB: a buy in the base asset,
//! a sell in the quote asset ([`FeeSchedule::spot_fee`]).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use makerbook_domain::{
    ClientOrderId, FeeSchedule, Fill, Liquidity, Mode, Order, OrderRequest, OrderStatus, OrderType,
    Price, Side, Symbol, SymbolRules, TimeInForce, TopOfBook, Trade, TsMs,
};
use makerbook_risk::KillSwitch;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::{Clock, ExecError, ExecEvent, Executor, OrderState};

/// Capacity of the event broadcast channel.
const EVENT_CAPACITY: usize = 16_384;

#[derive(Debug, Default)]
struct Book {
    state: OrderState,
    fill_seq: BTreeMap<ClientOrderId, u64>,
}

#[derive(Debug)]
struct Core {
    rules: SymbolRules,
    fees: FeeSchedule,
    clock: Arc<dyn Clock>,
    events: broadcast::Sender<ExecEvent>,
    book: Mutex<Book>,
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, ev: ExecEvent) {
        // No subscribers is fine.
        let _ = self.events.send(ev);
    }

    fn transition(
        &self,
        book: &mut Book,
        id: &ClientOrderId,
        next: OrderStatus,
        ts_ms: TsMs,
        reason: Option<String>,
    ) -> Result<Order, ExecError> {
        let order = book.state.transition(id, next, ts_ms, reason)?;
        self.emit(ExecEvent::OrderUpdate(order.clone()));
        Ok(order)
    }

    /// Fills the full remaining qty of `id` at `price`; emits Fill then OrderUpdate.
    fn fill(
        &self,
        book: &mut Book,
        id: &ClientOrderId,
        price: Price,
        liquidity: Liquidity,
        ts_ms: TsMs,
    ) -> Result<Order, ExecError> {
        let order = book
            .state
            .get(id)
            .cloned()
            .ok_or_else(|| ExecError::UnknownOrder(id.as_str().to_string()))?;
        let qty = order.qty - order.filled_qty;
        let seq = book.fill_seq.entry(id.clone()).or_insert(0);
        *seq += 1;
        let (fee, fee_asset) =
            self.fees
                .spot_fee(&self.rules.symbol, order.side, price, qty, liquidity);
        let fill = Fill {
            fill_id: seq.to_string(),
            client_order_id: id.clone(),
            strategy_id: order.strategy_id,
            symbol: order.symbol.clone(),
            side: order.side,
            price,
            qty,
            fee,
            fee_asset,
            liquidity,
            mode: Mode::Paper,
            ts_ms,
        };
        let updated = book
            .state
            .apply_fill(&fill)?
            .ok_or_else(|| ExecError::NotOpen(id.as_str().to_string()))?;
        tracing::debug!(
            client_order_id = id.as_str(),
            %price,
            %qty,
            liquidity = liquidity.as_str(),
            "paper fill"
        );
        self.emit(ExecEvent::Fill(fill));
        self.emit(ExecEvent::OrderUpdate(updated.clone()));
        Ok(updated)
    }

    /// Reason to reject `req` before it becomes `new`, if any.
    fn precheck(&self, req: &OrderRequest, tob: Option<&TopOfBook>) -> Option<String> {
        if req.symbol != self.rules.symbol {
            return Some(format!(
                "symbol {} does not match executor symbol {}",
                req.symbol, self.rules.symbol
            ));
        }
        if req.mode != Mode::Paper {
            return Some(format!("mode {} is not paper", req.mode));
        }
        let price = match (req.order_type, req.price) {
            (OrderType::Market, _) => match tob {
                Some(t) => taker_price(t, req.side),
                None => return Some("no market data".to_string()),
            },
            (_, Some(p)) => p,
            (_, None) => return Some("limit order requires a price".to_string()),
        };
        if let Err(e) = self.rules.validate(price, req.qty) {
            return Some(e.to_string());
        }
        if req.order_type == OrderType::LimitMaker
            && tob.is_some_and(|t| marketable(t, req.side, price))
        {
            return Some("would immediately match".to_string());
        }
        None
    }

    fn submit(&self, req: &OrderRequest, tob: Option<TopOfBook>) -> Result<Order, ExecError> {
        let mut book = self.lock();
        if let Some(existing) = book.state.get(&req.client_order_id) {
            return Ok(existing.clone());
        }
        let id = req.client_order_id.clone();
        book.state.insert(req);
        let now = self.clock.now_ms();
        let tob = tob.filter(|t| t.symbol == self.rules.symbol);
        if let Some(reason) = self.precheck(req, tob.as_ref()) {
            tracing::debug!(client_order_id = id.as_str(), %reason, "paper order rejected");
            return self.transition(&mut book, &id, OrderStatus::Rejected, now, Some(reason));
        }
        let order = self.transition(&mut book, &id, OrderStatus::New, now, None)?;
        match (req.order_type, tob.as_ref(), req.price) {
            (OrderType::Market, Some(t), _) => self.fill(
                &mut book,
                &id,
                taker_price(t, req.side),
                Liquidity::Taker,
                now,
            ),
            (OrderType::Limit, Some(t), Some(p)) if marketable(t, req.side, p) => self.fill(
                &mut book,
                &id,
                taker_price(t, req.side),
                Liquidity::Taker,
                now,
            ),
            (OrderType::Limit, _, _) if req.time_in_force != TimeInForce::Gtc => {
                self.transition(&mut book, &id, OrderStatus::Expired, now, None)
            }
            _ => Ok(order),
        }
    }

    /// Fills every resting order that `crosses(side, limit)` says is traded through.
    fn fill_resting(&self, crosses: impl Fn(Side, Price) -> bool) {
        let mut book = self.lock();
        let now = self.clock.now_ms();
        for o in book.state.open_orders() {
            let Some(limit) = o.price else { continue };
            if o.order_type == OrderType::Market || !crosses(o.side, limit) {
                continue;
            }
            if let Err(e) = self.fill(&mut book, &o.client_order_id, limit, Liquidity::Maker, now) {
                tracing::warn!(client_order_id = o.client_order_id.as_str(), error = %e, "paper fill failed");
            }
        }
    }

    fn on_tob(&self, t: &TopOfBook) {
        if t.symbol != self.rules.symbol {
            return;
        }
        let (bid, ask) = (t.bid.price, t.ask.price);
        self.fill_resting(|side, limit| match side {
            Side::Buy => ask < limit,
            Side::Sell => bid > limit,
        });
    }

    fn on_trade(&self, t: &Trade) {
        if t.symbol != self.rules.symbol {
            return;
        }
        let px = t.price;
        self.fill_resting(|side, limit| match side {
            Side::Buy => px < limit,
            Side::Sell => px > limit,
        });
    }
}

/// Opposite best price: ask for a buy, bid for a sell.
fn taker_price(t: &TopOfBook, side: Side) -> Price {
    match side {
        Side::Buy => t.ask.price,
        Side::Sell => t.bid.price,
    }
}

/// Whether a limit at `price` would match immediately.
fn marketable(t: &TopOfBook, side: Side, price: Price) -> bool {
    match side {
        Side::Buy => price >= t.ask.price,
        Side::Sell => price <= t.bid.price,
    }
}

async fn run(
    core: Arc<Core>,
    mut tob: watch::Receiver<Option<TopOfBook>>,
    mut trades: broadcast::Receiver<Trade>,
    mut shutdown: watch::Receiver<bool>,
) {
    let (mut tob_open, mut trades_open) = (true, true);
    while tob_open || trades_open {
        tokio::select! {
            _ = shutdown.changed() => break,
            r = tob.changed(), if tob_open => match r {
                Ok(()) => {
                    let latest = tob.borrow_and_update().clone();
                    if let Some(t) = latest {
                        core.on_tob(&t);
                    }
                }
                Err(_) => tob_open = false,
            },
            r = trades.recv(), if trades_open => match r {
                Ok(t) => core.on_trade(&t),
                Err(RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "paper executor lagged on trades");
                }
                Err(RecvError::Closed) => trades_open = false,
            },
        }
    }
}

/// Paper executor for one symbol. Never talks to an exchange.
#[derive(Debug)]
pub struct PaperExecutor {
    core: Arc<Core>,
    top_of_book: watch::Receiver<Option<TopOfBook>>,
    kill: KillSwitch,
    shutdown_tx: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl PaperExecutor {
    /// Starts the executor and its background task that consumes `top_of_book` and
    /// `trades`. Must be called inside a tokio runtime.
    pub fn start(
        rules: SymbolRules,
        fees: FeeSchedule,
        top_of_book: watch::Receiver<Option<TopOfBook>>,
        trades: broadcast::Receiver<Trade>,
        kill: KillSwitch,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let core = Arc::new(Core {
            rules,
            fees,
            clock,
            events,
            book: Mutex::new(Book::default()),
        });
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let task = tokio::spawn(run(
            Arc::clone(&core),
            top_of_book.clone(),
            trades,
            shutdown_rx,
        ));
        Arc::new(Self {
            core,
            top_of_book,
            kill,
            shutdown_tx,
            task: Mutex::new(Some(task)),
        })
    }

    /// Stops the background task and waits for it to finish.
    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let handle = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(h) = handle {
            let _ = h.await;
        }
    }
}

impl Drop for PaperExecutor {
    fn drop(&mut self) {
        let handle = self
            .task
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(h) = handle {
            h.abort();
        }
    }
}

#[async_trait::async_trait]
impl Executor for PaperExecutor {
    fn mode(&self) -> Mode {
        Mode::Paper
    }

    async fn submit(&self, req: OrderRequest) -> Result<Order, ExecError> {
        if self.kill.is_halted() {
            return Err(ExecError::Halted);
        }
        let tob = self.top_of_book.borrow().clone();
        self.core.submit(&req, tob)
    }

    async fn cancel(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExecError> {
        let mut book = self.core.lock();
        let status = match book.state.get(id) {
            Some(o) if &o.symbol == symbol => o.status,
            _ => return Err(ExecError::UnknownOrder(id.as_str().to_string())),
        };
        if !status.is_open() {
            return Err(ExecError::NotOpen(id.as_str().to_string()));
        }
        let now = self.core.clock.now_ms();
        self.core
            .transition(&mut book, id, OrderStatus::Canceled, now, None)
    }

    async fn cancel_all(&self) -> Result<Vec<Order>, ExecError> {
        let mut book = self.core.lock();
        let now = self.core.clock.now_ms();
        book.state
            .open_orders()
            .iter()
            .map(|o| {
                self.core.transition(
                    &mut book,
                    &o.client_order_id,
                    OrderStatus::Canceled,
                    now,
                    None,
                )
            })
            .collect()
    }

    async fn open_orders(&self) -> Result<Vec<Order>, ExecError> {
        Ok(self.core.lock().state.open_orders())
    }

    fn subscribe(&self) -> broadcast::Receiver<ExecEvent> {
        self.core.events.subscribe()
    }
}
