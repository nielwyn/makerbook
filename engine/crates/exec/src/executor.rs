//! The executor trait (C3).

use makerbook_domain::{ClientOrderId, Fill, Mode, Order, OrderRequest, Symbol};

use crate::ExecError;

/// Something an executor reports.
#[derive(Debug, Clone, PartialEq)]
pub enum ExecEvent {
    /// New order status.
    OrderUpdate(Order),
    /// An execution.
    Fill(Fill),
}

/// Places and cancels orders in one mode.
#[async_trait::async_trait]
pub trait Executor: Send + Sync {
    /// The mode this executor trades in.
    fn mode(&self) -> Mode;
    /// Validates against SymbolRules, assigns no new id (uses req.client_order_id), and returns
    /// the order in its first status. Submitting the same client_order_id twice is idempotent.
    async fn submit(&self, req: OrderRequest) -> Result<Order, ExecError>;
    /// Cancels one open order.
    async fn cancel(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExecError>;
    /// Cancels every open order.
    async fn cancel_all(&self) -> Result<Vec<Order>, ExecError>;
    /// Currently open orders.
    async fn open_orders(&self) -> Result<Vec<Order>, ExecError>;
    /// Every status change and fill, in the order they happened.
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<ExecEvent>;
}
