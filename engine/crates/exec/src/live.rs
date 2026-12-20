//! Live executor for one symbol on an [`Exchange`] (Binance spot testnet only).
//!
//! The exchange is the source of truth. Local state ([`OrderState`]) is advanced from three
//! inputs, all deduplicated so each change is emitted once:
//! - submit / cancel responses,
//! - user-data-stream execution reports ([`LiveExecutor::on_execution`]),
//! - [`LiveExecutor::reconcile`] (at start, after every stream reconnect and every 60 s):
//!   own fills since the last seen fill, open orders, and a lookup of every locally open order
//!   the exchange no longer lists. An order the exchange keeps not knowing (3 consecutive
//!   "not found" lookups over >= 30 s) is written off: pending → rejected, open → expired. If
//!   the exchange shows it after all (listing, stream report or fill) it is reopened and its
//!   fills applied.
//!
//! Ownership: orders this executor submits carry their strategy. Orders first seen on the
//! exchange (e.g. after an engine restart) belong to the strategy that registered their
//! client_order_id with [`LiveExecutor::set_owned`]; until then they are unowned (`strategy_id`
//! None) and their fills are kept so the owner gets them, once, when it registers.
//!
//! Fill-driven statuses (partially_filled, filled) only come from fills, so the C4 order
//! `order_update → fill → order_update` holds. A terminal status reported while fills are still
//! missing locally waits until the fills arrive.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use makerbook_domain::{
    ClientOrderId, Exchange, ExchangeError, Fill, FilterOrder, Mode, Order, OrderRequest,
    OrderStatus, OrderType, Side, StrategyId, Symbol, SymbolFilters, SymbolRules, TopOfBook, TsMs,
};
use makerbook_risk::KillSwitch;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;

use crate::{Clock, ExecError, ExecEvent, Executor, OrderState};

const EVENT_CAPACITY: usize = 16_384;
/// Periodic reconcile.
const RECONCILE_EVERY: Duration = Duration::from_secs(60);
/// While halted, open orders are re-swept (reconcile + cancel) this often.
const HALTED_SWEEP_EVERY: Duration = Duration::from_secs(10);
/// A cancel that failed for a transient reason (rate limit, clock skew, timeout) is retried
/// this many times in total ...
const CANCEL_ATTEMPTS: u32 = 4;
/// ... waiting this long before the first retry (doubling), or the exchange's Retry-After
/// (capped at [`CANCEL_MAX_WAIT`]).
const CANCEL_RETRY_BASE: Duration = Duration::from_millis(250);
const CANCEL_MAX_WAIT: Duration = Duration::from_secs(60);
/// Prefix of every makerbook client order id (`ClientOrderId::new_random`).
const MAKERBOOK_ID_PREFIX: &str = "mb";
/// cancel_all waits this long (inside the C4 1 s halt budget); later confirmations still apply.
const CANCEL_ALL_TIMEOUT: Duration = Duration::from_millis(800);
/// An order the exchange does not know is written off only after this many consecutive
/// "not found" lookups ...
const WRITE_OFF_MISSES: u32 = 3;
/// ... spanning at least this long (an unknown-outcome submit may still be in flight).
const WRITE_OFF_AFTER_MS: i64 = 30_000;
/// Reason of a write-off of a pending order (unknown submit outcome, never found).
const NOT_FOUND_REASON: &str = "not found on exchange";
/// Reason of a write-off of an open order that vanished from the exchange.
const VANISHED_REASON: &str = "vanished from exchange";

/// Consecutive "not found" lookups of one order.
#[derive(Debug, Clone, Copy)]
struct Misses {
    count: u32,
    first_ms: TsMs,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
struct Book {
    state: OrderState,
    /// Newest own fill seen; the next reconcile asks for fills since then.
    since_ms: TsMs,
    /// Registered owners of orders first seen on the exchange ([`LiveExecutor::set_owned`]).
    owners: BTreeMap<ClientOrderId, StrategyId>,
    /// Fills of known orders without an owner, replayed to the owner when it registers.
    unowned_fills: BTreeMap<ClientOrderId, Vec<Fill>>,
    /// "Not found" lookups per order since it was last seen on the exchange.
    misses: BTreeMap<ClientOrderId, Misses>,
    /// Orders closed locally because the exchange kept not knowing them. Reopened (and their
    /// fills applied) if the exchange shows them after all.
    written_off: BTreeSet<ClientOrderId>,
}

impl Book {
    fn owner(&self, order: &Order) -> Option<StrategyId> {
        order
            .strategy_id
            .or_else(|| self.owners.get(&order.client_order_id).copied())
    }

    /// `order` with its owner filled in.
    fn attribute(&self, mut order: Order) -> Order {
        order.strategy_id = self.owner(&order);
        order
    }

    fn open_orders(&self) -> Vec<Order> {
        self.state
            .open_orders()
            .into_iter()
            .map(|o| self.attribute(o))
            .collect()
    }
}

struct Core {
    ex: Arc<dyn Exchange>,
    symbol: Symbol,
    rules: Mutex<SymbolRules>,
    /// Status and extra exchange filters, once known ([`LiveExecutor::set_filters`]).
    filters: Mutex<Option<SymbolFilters>>,
    /// Current top of book, for market notional and the percent-price band.
    reference: Mutex<Option<watch::Receiver<Option<TopOfBook>>>>,
    /// Set by a -1013 (filter failure) reject: the rules may have changed.
    rules_stale: std::sync::atomic::AtomicBool,
    clock: Arc<dyn Clock>,
    events: broadcast::Sender<ExecEvent>,
    book: Mutex<Book>,
    /// Serialises submits and reconciles so reconcile never judges an in-flight order.
    op: tokio::sync::Mutex<()>,
    kill: KillSwitch,
}

/// Cancel errors worth retrying: the order may still be open.
fn cancel_retry_wait(e: &ExecError, attempt: u32) -> Option<Duration> {
    let backoff = CANCEL_RETRY_BASE.saturating_mul(1 << attempt.min(8));
    match e {
        ExecError::Exchange(ExchangeError::RateLimited { retry_after_ms }) => Some(
            retry_after_ms
                .map_or(backoff, Duration::from_millis)
                .min(CANCEL_MAX_WAIT),
        ),
        ExecError::Exchange(
            ExchangeError::Timeout
            | ExchangeError::Network(_)
            | ExchangeError::Rejected { code: -1021, .. },
        ) => Some(backoff),
        _ => None,
    }
}

/// Binance cancel codes meaning the order is not open (any more): -2011 "Unknown order sent",
/// -2013 "Order does not exist".
fn is_gone(e: &ExchangeError) -> bool {
    matches!(
        e,
        ExchangeError::Rejected {
            code: -2011 | -2013,
            ..
        } | ExchangeError::NotFound(_)
    )
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, Book> {
        lock(&self.book)
    }

    fn emit(&self, ev: ExecEvent) {
        let _ = self.events.send(ev);
    }

    fn transition(
        &self,
        book: &mut Book,
        id: &ClientOrderId,
        next: OrderStatus,
        ts_ms: TsMs,
        reason: Option<String>,
    ) -> Option<Order> {
        match book.state.transition(id, next, ts_ms, reason) {
            Ok(o) => {
                let o = book.attribute(o);
                self.emit(ExecEvent::OrderUpdate(o.clone()));
                Some(o)
            }
            Err(e) => {
                tracing::warn!(client_order_id = id.as_str(), error = %e, "live order transition skipped");
                None
            }
        }
    }

    /// Inserts an order first seen on the exchange (no event; its first status change emits).
    fn ensure_known(book: &mut Book, remote: &Order) {
        if book.state.get(&remote.client_order_id).is_none() {
            let strategy_id = book.owner(remote);
            book.state.insert(&OrderRequest {
                client_order_id: remote.client_order_id.clone(),
                strategy_id,
                symbol: remote.symbol.clone(),
                side: remote.side,
                order_type: remote.order_type,
                time_in_force: remote.time_in_force,
                qty: remote.qty,
                price: remote.price,
                mode: Mode::Live,
                ts_ms: remote.created_ms,
            });
        }
    }

    /// Reopens a written-off order the exchange shows after all (emits its order_update).
    fn revive(&self, book: &mut Book, id: &ClientOrderId, ts_ms: TsMs) -> Option<Order> {
        if !book.written_off.remove(id) {
            return None;
        }
        match book.state.revive(id, ts_ms) {
            Ok(o) => {
                tracing::warn!(client_order_id = id.as_str(), status = %o.status, "written-off order found on exchange; reopened");
                let o = book.attribute(o);
                self.emit(ExecEvent::OrderUpdate(o.clone()));
                Some(o)
            }
            Err(e) => {
                tracing::warn!(client_order_id = id.as_str(), error = %e, "could not reopen order");
                None
            }
        }
    }

    /// Applies the exchange's view of an order. Returns the order when its status changed.
    fn apply_order(&self, book: &mut Book, remote: &Order) -> Option<Order> {
        if remote.symbol != self.symbol {
            return None;
        }
        Self::ensure_known(book, remote);
        let id = &remote.client_order_id;
        book.misses.remove(id);
        let mut revived = None;
        if remote.status != OrderStatus::PendingNew {
            revived = self.revive(book, id, remote.updated_ms);
        }
        if let Some(eid) = &remote.exchange_order_id {
            if book
                .state
                .get(id)
                .is_some_and(|o| o.exchange_order_id.is_none())
            {
                let _ = book.state.set_exchange_order_id(id, eid.clone());
            }
        }
        let local = book.state.get(id)?.clone();
        let ts = remote.updated_ms.max(local.updated_ms);
        match remote.status {
            OrderStatus::PendingNew => None,
            OrderStatus::New | OrderStatus::PartiallyFilled | OrderStatus::Filled => (local.status
                == OrderStatus::PendingNew)
                .then(|| self.transition(book, id, OrderStatus::New, ts, None))
                .flatten()
                .or(revived),
            terminal @ (OrderStatus::Canceled | OrderStatus::Expired | OrderStatus::Rejected) => {
                if !local.status.is_open() || remote.filled_qty > local.filled_qty {
                    // Already final, or fills still missing (they arrive first).
                    return None;
                }
                if !local.status.can_transition_to(terminal) {
                    tracing::warn!(client_order_id = id.as_str(), from = %local.status, to = %terminal, "exchange status not allowed by C1; ignored");
                    return None;
                }
                self.transition(book, id, terminal, ts, remote.reject_reason.clone())
            }
        }
    }

    /// Applies one own fill (order must be known). Returns whether it was new.
    fn apply_fill(&self, book: &mut Book, fill: &Fill) -> bool {
        if fill.symbol != self.symbol {
            return false;
        }
        if book.written_off.contains(&fill.client_order_id) {
            // A fill of a written-off order: it existed after all; undo the write-off.
            self.revive(book, &fill.client_order_id, fill.ts_ms);
        }
        let Some(local) = book.state.get(&fill.client_order_id).cloned() else {
            return false;
        };
        let mut fill = fill.clone();
        fill.strategy_id = book.owner(&local);
        fill.mode = Mode::Live;
        if local.status == OrderStatus::PendingNew {
            // C4 rule 2: an order_update precedes any fill.
            self.transition(
                book,
                &fill.client_order_id,
                OrderStatus::New,
                fill.ts_ms,
                None,
            );
        }
        match book.state.apply_fill(&fill) {
            Ok(Some(updated)) => {
                book.since_ms = book.since_ms.max(fill.ts_ms);
                if fill.strategy_id.is_none() {
                    book.unowned_fills
                        .entry(fill.client_order_id.clone())
                        .or_default()
                        .push(fill.clone());
                }
                let updated = book.attribute(updated);
                self.emit(ExecEvent::Fill(fill));
                self.emit(ExecEvent::OrderUpdate(updated));
                true
            }
            Ok(None) => false,
            Err(e) => {
                tracing::warn!(client_order_id = fill.client_order_id.as_str(), fill_id = %fill.fill_id, error = %e, "live fill not applied");
                false
            }
        }
    }

    fn on_execution(&self, order: &Order, fill: Option<&Fill>) {
        let mut book = self.lock();
        self.apply_order(&mut book, order);
        if let Some(f) = fill {
            if self.apply_fill(&mut book, f) {
                // A terminal status in the same report could only apply after the fill.
                self.apply_order(&mut book, order);
            }
        }
    }

    /// Reason to reject before sending, if any. `open_orders` = orders open on the symbol.
    fn precheck(&self, req: &OrderRequest, open_orders: usize) -> Option<String> {
        if req.symbol != self.symbol {
            return Some(format!(
                "symbol {} does not match executor symbol {}",
                req.symbol, self.symbol
            ));
        }
        if req.mode != Mode::Live {
            return Some(format!("mode {} is not live", req.mode));
        }
        let rules = lock(&self.rules).clone();
        let basic = match (req.order_type, req.price) {
            (OrderType::Market, _) => {
                if req.qty <= makerbook_domain::Decimal::ZERO
                    || rules.round_qty(req.qty) != req.qty
                    || req.qty < rules.min_qty
                {
                    Some(format!("invalid market order qty {}", req.qty))
                } else {
                    None
                }
            }
            (_, None) => Some("limit order requires a price".to_string()),
            (_, Some(p)) => rules.validate(p, req.qty).err().map(|e| e.to_string()),
        };
        if basic.is_some() {
            return basic;
        }
        let market = req.order_type == OrderType::Market;
        let reference = lock(&self.reference).as_ref().and_then(|rx| {
            rx.borrow().as_ref().map(|t| match (market, req.side) {
                // What a market order would trade against; mid for the limit band.
                (true, Side::Buy) => t.ask.price,
                (true, Side::Sell) => t.bid.price,
                (false, _) => (t.bid.price + t.ask.price) / makerbook_domain::Decimal::TWO,
            })
        });
        let Some(filters) = lock(&self.filters).clone() else {
            // Filters unknown: assume min notional applies to market orders (Binance default).
            let n = reference
                .filter(|_| market)
                .and_then(|p| p.checked_mul(req.qty))?;
            return (n < rules.min_notional).then(|| {
                format!(
                    "market notional ~{n} below min notional {}",
                    rules.min_notional
                )
            });
        };
        filters.violation(&FilterOrder {
            side: req.side,
            market,
            price: req.price,
            qty: req.qty,
            reference,
            open_orders,
        })
    }

    async fn submit(&self, req: OrderRequest) -> Result<Order, ExecError> {
        let _op = self.op.lock().await;
        // Re-checked under the lock: a submit queued behind a reconcile while halt ran must
        // not go out (checklist #12).
        if self.kill.is_halted() {
            return Err(ExecError::Halted);
        }
        let id = req.client_order_id.clone();
        {
            let mut book = self.lock();
            if let Some(existing) = book.state.get(&id) {
                return Ok(existing.clone());
            }
            let open_on_symbol = book.state.open_orders().len();
            book.state.insert(&req);
            if let Some(reason) = self.precheck(&req, open_on_symbol) {
                let now = self.clock.now_ms();
                return self
                    .transition(&mut book, &id, OrderStatus::Rejected, now, Some(reason))
                    .ok_or_else(|| ExecError::UnknownOrder(id.as_str().to_string()));
            }
        }
        match self.ex.place_order(&req).await {
            Ok(remote) => {
                let needs_fills = {
                    let mut book = self.lock();
                    self.apply_order(&mut book, &remote);
                    book.state
                        .get(&id)
                        .is_some_and(|o| remote.filled_qty > o.filled_qty)
                };
                if needs_fills {
                    // Matched on arrival: pull the fills now (the stream may also deliver them).
                    if let Err(e) = self.reconcile_fills(req.ts_ms.min(remote.created_ms)).await {
                        tracing::warn!(client_order_id = id.as_str(), error = %e, "fetching submit fills failed");
                    }
                }
                // Halt ran while this order was in flight (its cancel found nothing yet):
                // cancel it now that it landed.
                let open = self
                    .lock()
                    .state
                    .get(&id)
                    .is_some_and(|o| o.status.is_open());
                if self.kill.is_halted() && open {
                    tracing::warn!(
                        client_order_id = id.as_str(),
                        "order landed after halt; canceling"
                    );
                    if let Err(e) = self.cancel_with_retry(&req.symbol, &id).await {
                        tracing::warn!(client_order_id = id.as_str(), error = %e, "cancel of order landed after halt failed; halted sweep retries");
                    }
                }
            }
            Err(e @ (ExchangeError::Rejected { .. } | ExchangeError::RateLimited { .. })) => {
                if matches!(e, ExchangeError::Rejected { code: -1013, .. }) {
                    // Filter failure: the exchange's rules may have changed; refresh them.
                    self.rules_stale
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                // Definitely not placed.
                let now = self.clock.now_ms();
                let mut book = self.lock();
                self.transition(
                    &mut book,
                    &id,
                    OrderStatus::Rejected,
                    now,
                    Some(format!("exchange: {e}")),
                );
            }
            Err(e) => {
                // Outcome unknown: stays pending_new; reconcile settles it.
                tracing::warn!(client_order_id = id.as_str(), error = %e, "live submit outcome unknown");
                return Err(ExecError::Exchange(e));
            }
        }
        self.lock()
            .state
            .get(&id)
            .cloned()
            .ok_or_else(|| ExecError::UnknownOrder(id.as_str().to_string()))
    }

    async fn cancel(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExecError> {
        match self.lock().state.get(id) {
            Some(o) if &o.symbol == symbol && o.status.is_open() => {}
            Some(o) if &o.symbol == symbol => {
                return Err(ExecError::NotOpen(id.as_str().to_string()))
            }
            _ => return Err(ExecError::UnknownOrder(id.as_str().to_string())),
        }
        match self.ex.cancel_order(symbol, id).await {
            Ok(remote) => {
                let mut book = self.lock();
                self.apply_order(&mut book, &remote);
                book.state
                    .get(id)
                    .cloned()
                    .map(|o| book.attribute(o))
                    .ok_or_else(|| ExecError::UnknownOrder(id.as_str().to_string()))
            }
            Err(e) if is_gone(&e) => {
                // Already gone (filled, canceled elsewhere, or by a concurrent cancel) - or not
                // there yet (a submit still in flight; that submit cancels it if halted).
                if let Ok(remote) = self.ex.get_order(symbol, id).await {
                    let mut book = self.lock();
                    self.apply_order(&mut book, &remote);
                }
                Err(ExecError::NotOpen(id.as_str().to_string()))
            }
            // Anything else (rate limit, -1021, timeout, other codes): the order may still be
            // open; never treat it as gone.
            Err(e) => Err(ExecError::Exchange(e)),
        }
    }

    /// [`Core::cancel`], retrying transient failures (bounded, honouring Retry-After).
    async fn cancel_with_retry(
        &self,
        symbol: &Symbol,
        id: &ClientOrderId,
    ) -> Result<Order, ExecError> {
        let mut attempt = 0;
        loop {
            match self.cancel(symbol, id).await {
                Err(e) if attempt + 1 < CANCEL_ATTEMPTS => {
                    let Some(wait) = cancel_retry_wait(&e, attempt) else {
                        return Err(e);
                    };
                    tracing::warn!(client_order_id = id.as_str(), error = %e, wait_ms = wait.as_millis() as u64, "live cancel failed; retrying");
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    /// While halted: cancels every locally open makerbook order (reconcile has just listed
    /// the exchange's; other orders on the account are left alone). Returns the number
    /// canceled.
    async fn sweep_halted(&self) -> usize {
        let open: Vec<Order> = self
            .lock()
            .open_orders()
            .into_iter()
            .filter(|o| o.client_order_id.as_str().starts_with(MAKERBOOK_ID_PREFIX))
            .collect();
        let mut n = 0;
        for o in open {
            match self.cancel_with_retry(&o.symbol, &o.client_order_id).await {
                Ok(_) => {
                    tracing::warn!(
                        client_order_id = o.client_order_id.as_str(),
                        "halted: canceled open order"
                    );
                    n += 1;
                }
                Err(ExecError::NotOpen(_) | ExecError::UnknownOrder(_)) => {}
                Err(e) => {
                    tracing::warn!(client_order_id = o.client_order_id.as_str(), error = %e, "halted: cancel failed; next sweep retries")
                }
            }
        }
        n
    }

    fn set_owned(&self, strategy: StrategyId, ids: Vec<ClientOrderId>) {
        let mut book = self.lock();
        for id in ids {
            let known_owner = book
                .owners
                .get(&id)
                .copied()
                .or_else(|| book.state.get(&id).and_then(|o| o.strategy_id));
            match known_owner {
                Some(s) if s == strategy => continue,
                Some(other) => {
                    tracing::warn!(client_order_id = id.as_str(), owner = %other, claimed_by = %strategy, "order already owned; claim ignored");
                    continue;
                }
                None => {}
            }
            book.owners.insert(id.clone(), strategy);
            // Already seen while unowned: replay its fills and current state to the owner.
            let Some(local) = book.state.get(&id).cloned() else {
                continue;
            };
            for mut f in book.unowned_fills.remove(&id).unwrap_or_default() {
                f.strategy_id = Some(strategy);
                self.emit(ExecEvent::Fill(f));
            }
            self.emit(ExecEvent::OrderUpdate(book.attribute(local)));
        }
    }

    async fn reconcile_fills(&self, since_ms: TsMs) -> Result<usize, ExecError> {
        let fills = self.ex.my_fills(&self.symbol, since_ms).await?;
        let mut n = 0;
        for f in fills {
            let known = self.lock().state.get(&f.client_order_id).is_some();
            if !known {
                match self.ex.get_order(&self.symbol, &f.client_order_id).await {
                    Ok(remote) => {
                        let mut book = self.lock();
                        Self::ensure_known(&mut book, &remote);
                    }
                    Err(e) => {
                        tracing::warn!(client_order_id = f.client_order_id.as_str(), error = %e, "unknown order of fill");
                        continue;
                    }
                }
            }
            if self.apply_fill(&mut self.lock(), &f) {
                n += 1;
            }
        }
        Ok(n)
    }

    async fn reconcile(&self) -> Result<usize, ExecError> {
        let _op = self.op.lock().await;
        let since = self.lock().since_ms;
        let mut changes = self.reconcile_fills(since).await?;
        let remote_open = self.ex.open_orders(&self.symbol).await?;
        let listed: BTreeSet<ClientOrderId> = remote_open
            .iter()
            .map(|o| o.client_order_id.clone())
            .collect();
        {
            let mut book = self.lock();
            for o in &remote_open {
                if self.apply_order(&mut book, o).is_some() {
                    changes += 1;
                }
            }
        }
        // Locally open orders the exchange no longer lists, plus owned orders never seen yet
        // (e.g. filled or canceled while the engine was down).
        let missing: Vec<ClientOrderId> = {
            let book = self.lock();
            let mut ids: BTreeSet<ClientOrderId> = book
                .state
                .open_orders()
                .into_iter()
                .map(|o| o.client_order_id)
                .collect();
            ids.extend(
                book.owners
                    .keys()
                    .filter(|id| book.state.get(id).is_none())
                    .cloned(),
            );
            ids.into_iter().filter(|id| !listed.contains(id)).collect()
        };
        for id in missing {
            match self.ex.get_order(&self.symbol, &id).await {
                Ok(remote) => {
                    let (changed, refetch_from) = {
                        let mut book = self.lock();
                        let changed = self.apply_order(&mut book, &remote).is_some();
                        // Done on the exchange but fills missing locally (older than the
                        // fill cursor): fetch them from the order's start.
                        let refetch = book.state.get(&id).is_some_and(|o| {
                            o.status.is_open()
                                && !remote.status.is_open()
                                && remote.filled_qty > o.filled_qty
                        });
                        (changed, refetch.then_some(remote.created_ms))
                    };
                    if changed {
                        changes += 1;
                    }
                    if let Some(from) = refetch_from {
                        changes += self.reconcile_fills(from).await?;
                        if self.apply_order(&mut self.lock(), &remote).is_some() {
                            changes += 1;
                        }
                    }
                }
                Err(ExchangeError::NotFound(_)) => {
                    let now = self.clock.now_ms();
                    let mut book = self.lock();
                    let Some(local) = book.state.get(&id).cloned() else {
                        // An owned id the exchange does not know: ignored from now on.
                        book.owners.remove(&id);
                        tracing::debug!(
                            client_order_id = id.as_str(),
                            "owned order not on exchange; ignored"
                        );
                        continue;
                    };
                    let m = *book
                        .misses
                        .entry(id.clone())
                        .and_modify(|m| m.count += 1)
                        .or_insert(Misses {
                            count: 1,
                            first_ms: now,
                        });
                    if m.count < WRITE_OFF_MISSES || now - m.first_ms < WRITE_OFF_AFTER_MS {
                        tracing::info!(
                            client_order_id = id.as_str(),
                            misses = m.count,
                            "order not found on exchange; will look again"
                        );
                        continue;
                    }
                    let (next, reason) = if local.status == OrderStatus::PendingNew {
                        (OrderStatus::Rejected, NOT_FOUND_REASON)
                    } else {
                        (OrderStatus::Expired, VANISHED_REASON)
                    };
                    if self
                        .transition(&mut book, &id, next, now, Some(reason.into()))
                        .is_some()
                    {
                        tracing::warn!(client_order_id = id.as_str(), misses = m.count, status = %next, "order written off: {reason}");
                        book.misses.remove(&id);
                        book.written_off.insert(id.clone());
                        changes += 1;
                    }
                }
                Err(e) => {
                    tracing::warn!(client_order_id = id.as_str(), error = %e, "reconcile lookup failed")
                }
            }
        }
        if self.kill.is_halted() {
            changes += self.sweep_halted().await;
        }
        if changes > 0 {
            tracing::info!(symbol = %self.symbol, changes, "live reconcile applied changes");
        }
        Ok(changes)
    }
}

/// Reconciles every 60 s; while halted every 10 s, canceling whatever is still open.
async fn periodic(core: Weak<Core>, mut shutdown: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(HALTED_SWEEP_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    let mut since_reconcile = Duration::ZERO;
    loop {
        tokio::select! {
            _ = shutdown.changed() => return,
            _ = tick.tick() => {}
        }
        since_reconcile += HALTED_SWEEP_EVERY;
        let Some(core) = core.upgrade() else { return };
        if !core.kill.is_halted() && since_reconcile < RECONCILE_EVERY {
            continue;
        }
        since_reconcile = Duration::ZERO;
        if let Err(e) = core.reconcile().await {
            tracing::warn!(symbol = %core.symbol, error = %e, "periodic reconcile failed");
            if core.kill.is_halted() {
                // Reconcile could not list the exchange; still cancel what is known.
                core.sweep_halted().await;
            }
        }
    }
}

/// Live executor for one symbol. Shared by every live strategy on that symbol.
pub struct LiveExecutor {
    core: Arc<Core>,
    kill: KillSwitch,
    shutdown_tx: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for LiveExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveExecutor")
            .field("symbol", &self.core.symbol)
            .finish_non_exhaustive()
    }
}

impl LiveExecutor {
    /// Reconciles once (own fills since `since_ms`, open orders), then reconciles every 60 s
    /// in the background. Must be called inside a tokio runtime.
    pub async fn start(
        ex: Arc<dyn Exchange>,
        symbol: Symbol,
        rules: SymbolRules,
        kill: KillSwitch,
        clock: Arc<dyn Clock>,
        since_ms: TsMs,
    ) -> Result<Arc<Self>, ExecError> {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let core = Arc::new(Core {
            ex,
            symbol,
            rules: Mutex::new(rules),
            filters: Mutex::new(None),
            reference: Mutex::new(None),
            rules_stale: std::sync::atomic::AtomicBool::new(false),
            clock,
            events,
            book: Mutex::new(Book {
                state: OrderState::new(),
                since_ms,
                owners: BTreeMap::new(),
                unowned_fills: BTreeMap::new(),
                misses: BTreeMap::new(),
                written_off: BTreeSet::new(),
            }),
            op: tokio::sync::Mutex::new(()),
            kill: kill.clone(),
        });
        core.reconcile().await?;
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let task = tokio::spawn(periodic(Arc::downgrade(&core), shutdown_rx));
        Ok(Arc::new(Self {
            core,
            kill,
            shutdown_tx,
            task: Mutex::new(Some(task)),
        }))
    }

    /// Brings local state in line with the exchange; returns the number of changes emitted.
    pub async fn reconcile(&self) -> Result<usize, ExecError> {
        self.core.reconcile().await
    }

    /// Applies one user-data-stream execution report (other symbols are ignored).
    pub fn on_execution(&self, order: &Order, fill: Option<&Fill>) {
        self.core.on_execution(order, fill);
    }

    /// The executor's symbol.
    pub fn symbol(&self) -> &Symbol {
        &self.core.symbol
    }

    /// Replaces the exchange rules orders are checked against (periodic refresh).
    pub fn set_rules(&self, rules: SymbolRules) {
        *lock(&self.core.rules) = rules;
        self.core
            .rules_stale
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// The exchange rules orders are checked against.
    pub fn rules(&self) -> SymbolRules {
        lock(&self.core.rules).clone()
    }

    /// Sets the symbol status and extra filters (max qty, market lot size, notional,
    /// percent price, max open orders) checked before sending. Orders are refused unless the
    /// status is TRADING. None = only [`SymbolRules`] are checked.
    pub fn set_filters(&self, filters: Option<SymbolFilters>) {
        *lock(&self.core.filters) = filters;
    }

    /// Sets the top of book used as the reference price for market-order notional and the
    /// percent-price band.
    pub fn set_reference(&self, tob: watch::Receiver<Option<TopOfBook>>) {
        *lock(&self.core.reference) = Some(tob);
    }

    /// Whether an exchange filter reject (-1013) since the last [`LiveExecutor::set_rules`]
    /// suggests the rules changed.
    pub fn rules_stale(&self) -> bool {
        self.core
            .rules_stale
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Registers `ids` as owned by `strategy` (orders first seen on the exchange, e.g. open
    /// in the DB before an engine restart). From now on their order_update and fill events
    /// carry `strategy`, and every reconcile also looks up owned ids it has never seen.
    /// Orders already seen while unowned are replayed now, once: their kept fills, then one
    /// order_update with the current state. Ids owned by another strategy, or already owned
    /// by this one, are skipped; ids the exchange does not know are dropped at the next
    /// reconcile.
    pub fn set_owned(&self, strategy: StrategyId, ids: Vec<ClientOrderId>) {
        self.core.set_owned(strategy, ids);
    }

    /// Known orders that no strategy owns, each with the fills kept for it (oldest first),
    /// sorted by (created_ms, client_order_id). Orders left by an earlier engine run show up
    /// here (C4 §4); their later events carry no strategy_id.
    pub fn unowned(&self) -> Vec<(Order, Vec<Fill>)> {
        let book = self.core.lock();
        let mut v: Vec<(Order, Vec<Fill>)> = book
            .state
            .orders()
            .filter(|o| book.owner(o).is_none())
            .map(|o| {
                let fills = book
                    .unowned_fills
                    .get(&o.client_order_id)
                    .cloned()
                    .unwrap_or_default();
                (o.clone(), fills)
            })
            .collect();
        v.sort_by(|a, b| {
            (a.0.created_ms, &a.0.client_order_id).cmp(&(b.0.created_ms, &b.0.client_order_id))
        });
        v
    }

    /// Stops the periodic reconcile.
    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let handle = lock(&self.task).take();
        if let Some(h) = handle {
            let _ = h.await;
        }
    }

    /// Stops the periodic reconcile without waiting (for synchronous drop paths). Open orders
    /// are left untouched.
    pub fn stop_background(&self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(h) = lock(&self.task).take() {
            h.abort();
        }
    }
}

impl Drop for LiveExecutor {
    fn drop(&mut self) {
        if let Some(h) = self
            .task
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            h.abort();
        }
    }
}

#[async_trait::async_trait]
impl Executor for LiveExecutor {
    fn mode(&self) -> Mode {
        Mode::Live
    }

    async fn submit(&self, req: OrderRequest) -> Result<Order, ExecError> {
        if self.kill.is_halted() {
            return Err(ExecError::Halted);
        }
        self.core.submit(req).await
    }

    async fn cancel(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExecError> {
        self.core.cancel(symbol, id).await
    }

    /// Cancels every open order concurrently, retrying transient failures (rate limit, -1021,
    /// timeout; bounded). Waits up to 800 ms; orders whose cancel is not confirmed by then are
    /// still returned (counted) and their cancels keep running. While halted, the periodic
    /// sweep keeps canceling anything still open.
    async fn cancel_all(&self) -> Result<Vec<Order>, ExecError> {
        let open = self.core.lock().open_orders();
        let handles: Vec<(Order, JoinHandle<Result<Order, ExecError>>)> = open
            .into_iter()
            .map(|o| {
                let core = Arc::clone(&self.core);
                let id = o.client_order_id.clone();
                let symbol = o.symbol.clone();
                (
                    o,
                    tokio::spawn(async move { core.cancel_with_retry(&symbol, &id).await }),
                )
            })
            .collect();
        let deadline = tokio::time::Instant::now() + CANCEL_ALL_TIMEOUT;
        let mut out = Vec::new();
        for (snapshot, mut h) in handles {
            match tokio::time::timeout_at(deadline, &mut h).await {
                Ok(Ok(Ok(order))) => out.push(order),
                Ok(Ok(Err(ExecError::NotOpen(_) | ExecError::UnknownOrder(_)))) => {}
                Ok(Ok(Err(e))) => {
                    tracing::warn!(client_order_id = snapshot.client_order_id.as_str(), error = %e, "live cancel failed");
                }
                Ok(Err(e)) => tracing::warn!(error = %e, "live cancel task failed"),
                Err(_) => {
                    tracing::warn!(
                        client_order_id = snapshot.client_order_id.as_str(),
                        "live cancel unconfirmed after 800 ms; counted"
                    );
                    out.push(snapshot);
                }
            }
        }
        Ok(out)
    }

    async fn open_orders(&self) -> Result<Vec<Order>, ExecError> {
        Ok(self.core.lock().open_orders())
    }

    fn subscribe(&self) -> broadcast::Receiver<ExecEvent> {
        self.core.events.subscribe()
    }
}
