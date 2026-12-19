//! Global trading halt flag shared between the server, risk and executors.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Cheap-to-clone halt flag; every clone shares the same state.
#[derive(Debug, Clone, Default)]
pub struct KillSwitch {
    halted: Arc<AtomicBool>,
}

impl KillSwitch {
    /// A new, not-halted switch.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop all trading until [`KillSwitch::resume`].
    pub fn halt(&self) {
        self.halted.store(true, Ordering::SeqCst);
    }

    /// Allow trading again.
    pub fn resume(&self) {
        self.halted.store(false, Ordering::SeqCst);
    }

    /// Whether trading is halted.
    pub fn is_halted(&self) -> bool {
        self.halted.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_is_not_halted() {
        assert!(!KillSwitch::new().is_halted());
    }

    #[test]
    fn halt_and_resume() {
        let k = KillSwitch::new();
        k.halt();
        assert!(k.is_halted());
        k.halt();
        assert!(k.is_halted());
        k.resume();
        assert!(!k.is_halted());
    }

    #[test]
    fn clones_share_state() {
        let a = KillSwitch::new();
        let b = a.clone();
        b.halt();
        assert!(a.is_halted());
        a.resume();
        assert!(!b.is_halted());
    }
}
