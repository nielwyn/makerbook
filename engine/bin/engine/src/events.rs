//! EventBus: assigns gap-free seq numbers, keeps a ring buffer for resume and fans events
//! out to live subscribers (C4 rules 1 and 3).

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use makerbook_domain::{EngineEvent, EventPayload, TsMs};
use tokio::sync::broadcast;
use tonic::Status;

struct Inner {
    next_seq: u64,
    buffer: VecDeque<EngineEvent>,
}

/// The single place engine events get their seq.
pub struct EventBus {
    run_id: String,
    capacity: usize,
    inner: Mutex<Inner>,
    tx: broadcast::Sender<EngineEvent>,
}

impl std::fmt::Debug for EventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventBus")
            .field("run_id", &self.run_id)
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

impl EventBus {
    /// New bus with a fresh UUIDv4 run id, keeping the last `capacity` events (min 1).
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        let (tx, _) = broadcast::channel(capacity.max(1024));
        Self {
            run_id: uuid::Uuid::new_v4().to_string(),
            capacity,
            inner: Mutex::new(Inner {
                next_seq: 1,
                buffer: VecDeque::with_capacity(capacity.min(16_384)),
            }),
            tx,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This engine run's id.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Assigns the next seq, buffers the event and sends it to live subscribers.
    pub fn publish(&self, ts_ms: TsMs, payload: EventPayload) -> u64 {
        let mut inner = self.lock();
        let seq = inner.next_seq;
        inner.next_seq += 1;
        let event = EngineEvent {
            seq,
            ts_ms,
            payload,
        };
        if inner.buffer.len() >= self.capacity {
            inner.buffer.pop_front();
        }
        inner.buffer.push_back(event.clone());
        // Sent under the lock so replay/live split in subscribe_from is exact.
        let _ = self.tx.send(event);
        seq
    }

    /// Seq of the last published event (0 = none yet).
    pub fn last_seq(&self) -> u64 {
        self.lock().next_seq - 1
    }

    /// Ok((replay, live)) or Err(FailedPrecondition) per C4 rule 3.
    pub fn subscribe_from(
        &self,
        run_id: &str,
        after_seq: u64,
    ) -> Result<(Vec<EngineEvent>, broadcast::Receiver<EngineEvent>), Status> {
        let inner = self.lock();
        let from_oldest = run_id.is_empty() && after_seq == 0;
        if !from_oldest && run_id != self.run_id {
            return Err(Status::failed_precondition(format!(
                "unknown engine_run_id {run_id:?}; current run is {}",
                self.run_id
            )));
        }
        let last = inner.next_seq - 1;
        if after_seq > last {
            return Err(Status::failed_precondition(format!(
                "after_seq {after_seq} is ahead of last_seq {last}"
            )));
        }
        // after_seq = 0 means "from the oldest buffered event".
        let oldest = inner.buffer.front().map_or(inner.next_seq, |e| e.seq);
        if after_seq != 0 && after_seq + 1 < oldest {
            return Err(Status::failed_precondition(format!(
                "after_seq {after_seq} was evicted; oldest buffered seq is {oldest}"
            )));
        }
        let replay = inner
            .buffer
            .iter()
            .filter(|e| e.seq > after_seq)
            .cloned()
            .collect();
        let rx = self.tx.subscribe();
        Ok((replay, rx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tonic::Code;

    fn resumed(n: u64) -> EventPayload {
        EventPayload::Resumed {
            reason: n.to_string(),
        }
    }

    #[test]
    fn seq_starts_at_one_and_last_seq() {
        let bus = EventBus::new(10);
        assert_eq!(bus.last_seq(), 0);
        assert_eq!(bus.publish(1, resumed(1)), 1);
        assert_eq!(bus.publish(2, resumed(2)), 2);
        assert_eq!(bus.last_seq(), 2);
        assert!(uuid::Uuid::parse_str(bus.run_id()).is_ok());
    }

    #[test]
    fn gap_free_under_concurrent_publish() {
        let bus = Arc::new(EventBus::new(100_000));
        let (_, mut rx) = bus.subscribe_from("", 0).unwrap();
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let bus = Arc::clone(&bus);
                std::thread::spawn(move || {
                    for i in 0..1000 {
                        bus.publish(i, resumed(t));
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(bus.last_seq(), 8000);
        let (replay, _) = bus.subscribe_from("", 0).unwrap();
        let seqs: Vec<u64> = replay.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, (1..=8000).collect::<Vec<_>>());
        // Live subscribers see the same order (broadcast channel cap >= 1024; drain in order).
        let mut got = Vec::new();
        while let Ok(e) = rx.try_recv() {
            got.push(e.seq);
        }
        assert!(got.windows(2).all(|w| w[1] == w[0] + 1));
    }

    #[test]
    fn replay_after_seq_then_live() {
        let bus = EventBus::new(10);
        for i in 1..=5 {
            bus.publish(i, resumed(i as u64));
        }
        let run = bus.run_id().to_string();
        let (replay, mut rx) = bus.subscribe_from(&run, 3).unwrap();
        assert_eq!(replay.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![4, 5]);
        bus.publish(6, resumed(6));
        assert_eq!(rx.try_recv().unwrap().seq, 6);
        let (replay, _) = bus.subscribe_from(&run, 6).unwrap();
        assert!(replay.is_empty());
    }

    #[test]
    fn evicted_is_failed_precondition() {
        let bus = EventBus::new(3);
        for i in 1..=10 {
            bus.publish(i, resumed(i as u64));
        }
        let run = bus.run_id().to_string();
        // Buffer holds 8, 9, 10.
        assert_eq!(
            bus.subscribe_from(&run, 6).unwrap_err().code(),
            Code::FailedPrecondition
        );
        let (replay, _) = bus.subscribe_from(&run, 7).unwrap();
        assert_eq!(
            replay.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![8, 9, 10]
        );
        assert_eq!(
            bus.subscribe_from(&run, 11).unwrap_err().code(),
            Code::FailedPrecondition
        );
    }

    #[test]
    fn wrong_run_id_is_failed_precondition() {
        let bus = EventBus::new(3);
        bus.publish(1, resumed(1));
        let e = bus.subscribe_from("other-run", 0).unwrap_err();
        assert_eq!(e.code(), Code::FailedPrecondition);
        assert_eq!(
            bus.subscribe_from("", 1).unwrap_err().code(),
            Code::FailedPrecondition
        );
    }

    #[test]
    fn empty_run_id_and_zero_is_oldest() {
        let bus = EventBus::new(2);
        for i in 1..=4 {
            bus.publish(i, resumed(i as u64));
        }
        let (replay, _) = bus.subscribe_from("", 0).unwrap();
        assert_eq!(replay.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![3, 4]);
        let run = bus.run_id().to_string();
        let (replay, _) = bus.subscribe_from(&run, 0).unwrap();
        assert_eq!(replay.len(), 2);
    }
}
