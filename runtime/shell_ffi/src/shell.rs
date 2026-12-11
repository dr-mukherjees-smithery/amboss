//! The runtime behind a handle, and the events a shell emitted through it
//! that are not answered yet: what a save waits for.

use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// What a handle is: the app's runtime, and the events emitted through the
/// handle that are not answered yet.
pub(crate) struct Shell<R> {
    pub(crate) runtime: R,
    pub(crate) unanswered: Arc<Unanswered>,
}

impl<R> Shell<R> {
    pub(crate) fn new(runtime: R) -> Self {
        Self {
            runtime,
            unanswered: Arc::default(),
        }
    }
}

/// The events emitted whose answer is not there yet, by the number each got
/// as it was emitted.
#[derive(Debug, Default)]
pub(crate) struct Unanswered {
    state: Mutex<State>,
    answered: Condvar,
}

#[derive(Debug, Default)]
struct State {
    next: u64,
    open: BTreeSet<u64>,
}

impl Unanswered {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An event is emitted: it is unanswered until what this returns is
    /// dropped – by whichever way its call ends.
    pub(crate) fn emitted(self: &Arc<Self>) -> Emitted {
        let mut state = self.state();
        let number = state.next;
        state.next += 1;
        state.open.insert(number);
        drop(state);
        Emitted {
            number,
            unanswered: Arc::clone(self),
        }
    }

    /// The events emitted until now: what [`Self::wait_for`] waits for.
    pub(crate) fn so_far(&self) -> SoFar {
        SoFar(self.state().next)
    }

    /// Waits until each event of `emitted` is answered, `at_most` so long;
    /// how many are not then.
    pub(crate) fn wait_for(&self, SoFar(before): SoFar, at_most: Duration) -> usize {
        let deadline = Instant::now() + at_most;
        let mut state = self.state();
        loop {
            let open = state.open.range(..before).count();
            let left = deadline.saturating_duration_since(Instant::now());
            if open == 0 || left.is_zero() {
                return open;
            }
            (state, _) = self
                .answered
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// The events emitted until a moment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SoFar(u64);

/// An emitted event, unanswered until this is dropped.
#[derive(Debug)]
pub(crate) struct Emitted {
    number: u64,
    unanswered: Arc<Unanswered>,
}

impl Drop for Emitted {
    fn drop(&mut self) {
        self.unanswered.state().open.remove(&self.number);
        self.unanswered.answered.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    // Scenario: two events are emitted, then a third after the moment waited
    // for: the wait ends once the first two are answered – in whichever
    // order –, the third still open. With nothing emitted it ends at once.
    #[test]
    fn a_wait_ends_with_the_events_emitted_before_it() {
        let unanswered = Arc::new(Unanswered::default());
        assert_eq!(unanswered.wait_for(unanswered.so_far(), LONG), 0);

        let first = unanswered.emitted();
        let second = unanswered.emitted();
        let before = unanswered.so_far();
        let _third = unanswered.emitted();
        let waiting = {
            let unanswered = Arc::clone(&unanswered);
            std::thread::spawn(move || unanswered.wait_for(before, LONG))
        };
        drop(second);
        assert_eq!(
            unanswered.wait_for(before, Duration::ZERO),
            1,
            "the first is open"
        );
        drop(first);
        assert_eq!(waiting.join().expect("the waiting thread"), 0);
    }

    // Scenario: an event is never answered: the wait ends all the same, and
    // says how many it ended without.
    #[test]
    fn a_wait_for_an_event_never_answered_ends() {
        let unanswered = Arc::new(Unanswered::default());
        let _never = unanswered.emitted();
        let before = unanswered.so_far();
        assert_eq!(unanswered.wait_for(before, Duration::from_millis(5)), 1);
    }
}
