//! Local order book and the Binance snapshot/diff synchronisation rules.

use std::collections::BTreeMap;

use makerbook_domain::{BookLevel, BookSnapshot, DepthUpdate, Price, Qty, Symbol, TopOfBook, TsMs};

/// Diffs buffered while waiting for a snapshot are capped at this many (oldest dropped).
const MAX_BUFFERED_DIFFS: usize = 10_000;

/// Local L2 order book for one symbol.
#[derive(Debug, Clone)]
pub struct OrderBook {
    symbol: Symbol,
    last_update_id: u64,
    has_snapshot: bool,
    bids: BTreeMap<Price, Qty>,
    asks: BTreeMap<Price, Qty>,
}

/// Result of applying a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// The diff changed the book.
    Applied,
    /// The diff was older than the book and ignored.
    Ignored,
}

/// Order-book errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BookError {
    /// Updates were missed; the book must be resynced.
    #[error("gap: expected first_update_id <= {expected}, got {got}")]
    Gap {
        /// last_update_id + 1.
        expected: u64,
        /// The diff's first_update_id.
        got: u64,
    },
    /// No snapshot has been applied yet.
    #[error("book not synced")]
    NotSynced,
}

fn set_levels(side: &mut BTreeMap<Price, Qty>, levels: &[BookLevel]) {
    for l in levels {
        if l.qty.is_zero() {
            side.remove(&l.price);
        } else {
            side.insert(l.price, l.qty);
        }
    }
}

fn level((price, qty): (&Price, &Qty)) -> BookLevel {
    BookLevel {
        price: *price,
        qty: *qty,
    }
}

impl OrderBook {
    /// Empty, unsynced book.
    pub fn new(symbol: Symbol) -> Self {
        Self {
            symbol,
            last_update_id: 0,
            has_snapshot: false,
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
        }
    }

    /// Replaces the whole book with `snap` (zero-qty levels are skipped).
    pub fn apply_snapshot(&mut self, snap: &BookSnapshot) {
        self.bids.clear();
        self.asks.clear();
        set_levels(&mut self.bids, &snap.bids);
        set_levels(&mut self.asks, &snap.asks);
        self.last_update_id = snap.last_update_id;
        self.has_snapshot = true;
    }

    /// Sync rule 5: `u <= L` → Ignored; `U > L + 1` → Gap; else apply (qty 0 removes), `L = u`.
    pub fn apply_diff(&mut self, diff: &DepthUpdate) -> Result<ApplyOutcome, BookError> {
        if !self.has_snapshot {
            return Err(BookError::NotSynced);
        }
        if diff.final_update_id <= self.last_update_id {
            return Ok(ApplyOutcome::Ignored);
        }
        let expected = self.last_update_id.saturating_add(1);
        if diff.first_update_id > expected {
            return Err(BookError::Gap {
                expected,
                got: diff.first_update_id,
            });
        }
        set_levels(&mut self.bids, &diff.bids);
        set_levels(&mut self.asks, &diff.asks);
        self.last_update_id = diff.final_update_id;
        Ok(ApplyOutcome::Applied)
    }

    /// Update id of the last applied snapshot or diff.
    pub fn last_update_id(&self) -> u64 {
        self.last_update_id
    }

    /// Highest bid.
    pub fn best_bid(&self) -> Option<BookLevel> {
        self.bids.iter().next_back().map(level)
    }

    /// Lowest ask.
    pub fn best_ask(&self) -> Option<BookLevel> {
        self.asks.iter().next().map(level)
    }

    /// Best bid and ask stamped `ts_ms`; None if either side is empty.
    pub fn top_of_book(&self, ts_ms: TsMs) -> Option<TopOfBook> {
        Some(TopOfBook {
            symbol: self.symbol.clone(),
            bid: self.best_bid()?,
            ask: self.best_ask()?,
            ts_ms,
        })
    }

    /// Up to `levels` levels per side, best first: (bids, asks).
    pub fn depth(&self, levels: usize) -> (Vec<BookLevel>, Vec<BookLevel>) {
        (
            self.bids.iter().rev().take(levels).map(level).collect(),
            self.asks.iter().take(levels).map(level).collect(),
        )
    }
}

/// Next step the caller must take for [`BookSync`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncAction {
    /// Nothing to do.
    None,
    /// Fetch a REST depth snapshot and pass it to [`BookSync::on_snapshot`].
    FetchSnapshot,
}

#[derive(Debug)]
enum SyncState {
    Buffering {
        buffer: Vec<DepthUpdate>,
        snapshot_requested: bool,
    },
    Synced(OrderBook),
}

/// Pure state machine for Binance book sync rules 1–6.
///
/// Diffs are buffered until a snapshot arrives; the first diff while unsynced asks for a
/// snapshot. A stale snapshot, a failed bridge or a later gap asks for a new one.
#[derive(Debug)]
pub struct BookSync {
    symbol: Symbol,
    state: SyncState,
}

impl BookSync {
    /// Unsynced; the first diff triggers [`SyncAction::FetchSnapshot`].
    pub fn new(symbol: Symbol) -> Self {
        Self {
            symbol,
            state: SyncState::Buffering {
                buffer: Vec::new(),
                snapshot_requested: false,
            },
        }
    }

    fn resync_with(&mut self, pending: Vec<DepthUpdate>) -> SyncAction {
        self.state = SyncState::Buffering {
            buffer: pending,
            snapshot_requested: true,
        };
        SyncAction::FetchSnapshot
    }

    /// Feed one diff from the stream.
    pub fn on_diff(&mut self, diff: DepthUpdate) -> SyncAction {
        match &mut self.state {
            SyncState::Synced(book) => match book.apply_diff(&diff) {
                Ok(_) => SyncAction::None,
                Err(_) => self.resync_with(vec![diff]),
            },
            SyncState::Buffering {
                buffer,
                snapshot_requested,
            } => {
                if buffer.len() >= MAX_BUFFERED_DIFFS {
                    buffer.remove(0);
                }
                buffer.push(diff);
                if *snapshot_requested {
                    SyncAction::None
                } else {
                    *snapshot_requested = true;
                    SyncAction::FetchSnapshot
                }
            }
        }
    }

    /// Feed a REST snapshot (rules 2–5). Ignored when already synced.
    pub fn on_snapshot(&mut self, snap: BookSnapshot) -> SyncAction {
        let SyncState::Buffering { buffer, .. } = &mut self.state else {
            return SyncAction::None;
        };
        // Rule 2: the snapshot must not predate the first buffered diff. A snapshot exactly
        // one update before it (L + 1 == U) still bridges, so only a real hole is stale.
        if let Some(first) = buffer.first() {
            if snap.last_update_id.saturating_add(1) < first.first_update_id {
                return SyncAction::FetchSnapshot;
            }
        }
        // Rule 3: drop diffs already contained in the snapshot.
        let pending: Vec<DepthUpdate> = std::mem::take(buffer)
            .into_iter()
            .filter(|d| d.final_update_id > snap.last_update_id)
            .collect();
        // Rule 4: the first remaining diff must bridge the snapshot.
        if let Some(first) = pending.first() {
            let next = snap.last_update_id.saturating_add(1);
            if !(first.first_update_id <= next && next <= first.final_update_id) {
                return self.resync_with(pending);
            }
        }
        // Rule 5.
        let mut book = OrderBook::new(self.symbol.clone());
        book.apply_snapshot(&snap);
        for (i, d) in pending.iter().enumerate() {
            if book.apply_diff(d).is_err() {
                return self.resync_with(pending[i..].to_vec());
            }
        }
        self.state = SyncState::Synced(book);
        SyncAction::None
    }

    /// Rule 6: drop the book and buffer again; the next diff asks for a snapshot.
    pub fn on_disconnect(&mut self) -> SyncAction {
        self.state = SyncState::Buffering {
            buffer: Vec::new(),
            snapshot_requested: false,
        };
        SyncAction::None
    }

    /// True when the book is synced.
    pub fn is_synced(&self) -> bool {
        matches!(self.state, SyncState::Synced(_))
    }

    /// The book, only when synced.
    pub fn book(&self) -> Option<&OrderBook> {
        match &self.state {
            SyncState::Synced(b) => Some(b),
            SyncState::Buffering { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    fn lv(p: Price, q: Qty) -> BookLevel {
        BookLevel { price: p, qty: q }
    }

    fn snap(id: u64) -> BookSnapshot {
        BookSnapshot {
            symbol: btc(),
            last_update_id: id,
            bids: vec![lv(dec!(36999.90), dec!(1.000)), lv(dec!(36999.00), dec!(2))],
            asks: vec![lv(dec!(37000.20), dec!(0.400)), lv(dec!(37001), dec!(3))],
        }
    }

    fn diff(first: u64, last: u64) -> DepthUpdate {
        DepthUpdate {
            symbol: btc(),
            first_update_id: first,
            final_update_id: last,
            bids: vec![lv(dec!(36999.90), dec!(1.200)), lv(dec!(36999.00), dec!(0))],
            asks: vec![lv(dec!(37000.20), dec!(0.500))],
            ts_ms: 7,
        }
    }

    #[test]
    fn snapshot_and_best() {
        let mut b = OrderBook::new(btc());
        assert_eq!(b.top_of_book(0), None);
        assert_eq!(b.apply_diff(&diff(1, 2)), Err(BookError::NotSynced));
        b.apply_snapshot(&snap(1000));
        assert_eq!(b.last_update_id(), 1000);
        assert_eq!(b.best_bid(), Some(lv(dec!(36999.90), dec!(1.000))));
        assert_eq!(b.best_ask(), Some(lv(dec!(37000.20), dec!(0.400))));
        let t = b.top_of_book(5).unwrap();
        assert_eq!(t.ts_ms, 5);
        assert!(t.bid.price < t.ask.price);
        let (bids, asks) = b.depth(10);
        assert_eq!(bids[0].price, dec!(36999.90));
        assert_eq!(bids[1].price, dec!(36999.00));
        assert_eq!(asks[1].price, dec!(37001));
        assert_eq!(b.depth(1).0.len(), 1);
    }

    #[test]
    fn apply_removes_ignores_and_gaps() {
        let mut b = OrderBook::new(btc());
        b.apply_snapshot(&snap(1000));
        assert_eq!(b.apply_diff(&diff(1001, 1005)), Ok(ApplyOutcome::Applied));
        assert_eq!(b.last_update_id(), 1005);
        assert_eq!(b.best_bid(), Some(lv(dec!(36999.90), dec!(1.200))));
        assert_eq!(b.depth(10).0.len(), 1, "qty 0 removed the level");
        assert_eq!(b.best_ask().unwrap().qty, dec!(0.500));
        assert_eq!(b.apply_diff(&diff(990, 1005)), Ok(ApplyOutcome::Ignored));
        assert_eq!(
            b.apply_diff(&diff(1007, 1009)),
            Err(BookError::Gap {
                expected: 1006,
                got: 1007
            })
        );
        assert_eq!(b.last_update_id(), 1005);
        // Overlapping diff is fine.
        assert_eq!(b.apply_diff(&diff(1003, 1008)), Ok(ApplyOutcome::Applied));
        assert_eq!(b.last_update_id(), 1008);
    }

    #[test]
    fn sync_buffers_then_applies() {
        let mut s = BookSync::new(btc());
        assert!(!s.is_synced());
        assert_eq!(s.on_diff(diff(998, 1000)), SyncAction::FetchSnapshot);
        assert_eq!(s.on_diff(diff(1001, 1005)), SyncAction::None);
        assert!(s.book().is_none());
        assert_eq!(s.on_snapshot(snap(1002)), SyncAction::None);
        assert!(s.is_synced());
        let b = s.book().unwrap();
        assert_eq!(b.last_update_id(), 1005);
        assert_eq!(b.best_bid().unwrap().qty, dec!(1.200));
        assert_eq!(s.on_diff(diff(1006, 1007)), SyncAction::None);
        assert_eq!(s.book().unwrap().last_update_id(), 1007);
        // Late snapshot ignored.
        assert_eq!(s.on_snapshot(snap(1)), SyncAction::None);
        assert_eq!(s.book().unwrap().last_update_id(), 1007);
    }

    #[test]
    fn stale_snapshot_refetches() {
        let mut s = BookSync::new(btc());
        assert_eq!(s.on_diff(diff(1001, 1005)), SyncAction::FetchSnapshot);
        assert_eq!(s.on_snapshot(snap(999)), SyncAction::FetchSnapshot);
        assert!(!s.is_synced());
        // L + 1 == U bridges (the fixture pair: snapshot 1000, diff 1001..=1005).
        assert_eq!(s.on_snapshot(snap(1000)), SyncAction::None);
        assert!(s.is_synced());
        assert_eq!(s.book().unwrap().last_update_id(), 1005);
    }

    #[test]
    fn bridging_rule() {
        // Buffered diffs skip 1006..=1009: after snapshot 1005 nothing bridges.
        let mut s = BookSync::new(btc());
        s.on_diff(diff(1001, 1005));
        s.on_diff(diff(1010, 1012));
        assert_eq!(s.on_snapshot(snap(1005)), SyncAction::FetchSnapshot);
        assert!(!s.is_synced());
        // A newer snapshot within the remaining diff bridges.
        assert_eq!(s.on_snapshot(snap(1011)), SyncAction::None);
        assert_eq!(s.book().unwrap().last_update_id(), 1012);

        // Snapshot covering every buffered diff → synced at the snapshot id.
        let mut s = BookSync::new(btc());
        s.on_diff(diff(1001, 1005));
        assert_eq!(s.on_snapshot(snap(1010)), SyncAction::None);
        assert_eq!(s.book().unwrap().last_update_id(), 1010);
    }

    #[test]
    fn gap_and_disconnect_resync() {
        let mut s = BookSync::new(btc());
        s.on_diff(diff(1001, 1005));
        s.on_snapshot(snap(1000));
        assert!(s.is_synced());
        assert_eq!(s.on_diff(diff(1010, 1012)), SyncAction::FetchSnapshot);
        assert!(!s.is_synced());
        assert_eq!(s.on_diff(diff(1013, 1014)), SyncAction::None);
        assert_eq!(s.on_snapshot(snap(1011)), SyncAction::None);
        assert_eq!(s.book().unwrap().last_update_id(), 1014);

        assert_eq!(s.on_disconnect(), SyncAction::None);
        assert!(!s.is_synced());
        assert_eq!(s.on_diff(diff(2001, 2002)), SyncAction::FetchSnapshot);
        assert_eq!(s.on_snapshot(snap(2001)), SyncAction::None);
        assert_eq!(s.book().unwrap().last_update_id(), 2002);
    }

    #[test]
    fn snapshot_without_buffered_diffs() {
        let mut s = BookSync::new(btc());
        assert_eq!(s.on_snapshot(snap(5)), SyncAction::None);
        assert!(s.is_synced());
        assert_eq!(s.on_diff(diff(9, 10)), SyncAction::FetchSnapshot);
    }
}
