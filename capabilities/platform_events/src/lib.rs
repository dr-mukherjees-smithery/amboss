//! What a platform observed, reported the moment it lands: a capability's
//! Swift, Kotlin or Rust threads report each platform event into the
//! capability's
//! [`Registry`], which hands it to the app's sink — or keeps it until the
//! app installed one, and replays it then, in order. A capability keeps one
//! registry of its own platform event type; the app installs a sink in each and
//! maps what arrives to its own facts. Order holds within a registry, and
//! across registries once their sinks are installed.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

/// Where the app takes the platform events: its queue (one call per platform
/// event, fast — it only enqueues).
pub type Sink<T> = Arc<dyn Fn(T) + Send + Sync>;

/// How many platform events wait for a sink before the oldest are dropped — a
/// bound for a process that never installs one.
pub const BUFFERED_MAX: usize = 1024;

enum Slot<T> {
    /// No sink yet: the platform events wait here, replayed at install.
    Buffer(VecDeque<T>),
    Installed(Sink<T>),
}

/// The platform events of one kind, for one process: a `static` of the
/// capability.
pub struct Registry<T> {
    slot: Mutex<Slot<T>>,
}

impl<T> Registry<T> {
    pub const fn new() -> Self {
        Self {
            slot: Mutex::new(Slot::Buffer(VecDeque::new())),
        }
    }

    /// Installs the app's sink and hands it what arrived before, in order.
    /// A later install (a new runtime) replaces it.
    pub fn install(&self, sink: Sink<T>) {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Slot::Buffer(buffered) = &mut *slot {
            std::mem::take(buffered)
                .into_iter()
                .for_each(|event| sink(event));
        }
        *slot = Slot::Installed(sink);
    }

    /// Reports a platform event: to the sink, or into the buffer until there is
    /// one.
    pub fn report(&self, event: T) {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *slot {
            Slot::Installed(sink) => sink(event),
            Slot::Buffer(buffered) => {
                if buffered.len() == BUFFERED_MAX {
                    buffered.pop_front();
                }
                buffered.push_back(event);
            }
        }
    }
}

impl<T> Default for Registry<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collecting() -> (Arc<Mutex<Vec<u8>>>, Sink<u8>) {
        let taken = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&taken);
        (
            taken,
            Arc::new(move |event| into.lock().unwrap().push(event)),
        )
    }

    // Scenario: a platform event lands before the app installed its sink (a
    // platform runs from the app's start). It waits, and the sink gets it
    // first at install, before what arrives later — nothing is polled,
    // nothing is lost.
    #[test]
    fn a_report_before_install_is_replayed_in_order() {
        let registry = Registry::new();
        registry.report(1);
        registry.report(2);
        let (taken, sink) = collecting();
        registry.install(sink);
        registry.report(3);
        assert_eq!(*taken.lock().unwrap(), vec![1, 2, 3]);
    }

    // Scenario: a new runtime installs its sink; what arrives from then on
    // goes there, not to the old one.
    #[test]
    fn a_second_install_replaces_the_sink() {
        let registry = Registry::new();
        let (first, sink) = collecting();
        registry.install(sink);
        registry.report(1);
        let (second, sink) = collecting();
        registry.install(sink);
        registry.report(2);
        assert_eq!(*first.lock().unwrap(), vec![1]);
        assert_eq!(*second.lock().unwrap(), vec![2]);
    }

    // Scenario: a process never installs a sink; the buffer keeps the
    // newest platform events, at most BUFFERED_MAX of them.
    #[test]
    fn the_buffer_keeps_the_newest() {
        let registry = Registry::new();
        (0..BUFFERED_MAX + 2).for_each(|n| registry.report(n));
        let taken = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&taken);
        registry.install(Arc::new(move |event| into.lock().unwrap().push(event)));
        let taken = taken.lock().unwrap();
        assert_eq!(taken.len(), BUFFERED_MAX);
        assert_eq!(taken.first(), Some(&2));
        assert_eq!(taken.last(), Some(&(BUFFERED_MAX + 1)));
    }
}
