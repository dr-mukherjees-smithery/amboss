//! Watching: after every step the runtime notes the watchers its flags
//! cover (`CoreEvent::watchers_of`) – the commands marked `#[watch]` – as
//! pending firings, one per watcher however many steps covered it. A
//! firing is a thing in the jobs' book (`crate::jobs`): run where the jobs
//! run, never two of one watcher at once, paced by their floor. The
//! firing takes its pending entry as it starts, so a change made while it
//! runs fires it once more after it.
//!
//! A firing has a **depth**: 1 when a step outside any firing noted it,
//! one more than the firing whose chain – its step and all that step led
//! to, on its thread and on its parallel groups' threads – noted it. A
//! pending firing keeps the greatest depth noted. One deeper than
//! [`crate::STEPS_A_RUN`] is not run: a chain that long holds a cycle.
//! Once-saved follow-ups and job runs are no firing's chain.

use std::cell::Cell;

use amboss_core::Watcher;

/// A firing waiting for its run.
struct Pending<Event> {
    watcher: Watcher<Event>,
    depth: usize,
}

/// The firings the steps owe, in the order noted – one per watcher.
pub(crate) struct Watching<Event> {
    pending: Vec<Pending<Event>>,
}

impl<Event> Default for Watching<Event> {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
        }
    }
}

impl<Event: Clone> Watching<Event> {
    /// Notes `watchers` as pending at `depth`; one already pending stays
    /// in its place, with the greater depth.
    pub(crate) fn note(&mut self, watchers: Vec<Watcher<Event>>, depth: usize) {
        for watcher in watchers {
            match self
                .pending
                .iter_mut()
                .find(|pending| pending.watcher.name == watcher.name)
            {
                Some(pending) => pending.depth = pending.depth.max(depth),
                None => self.pending.push(Pending { watcher, depth }),
            }
        }
    }

    /// The pending firings, in the order noted.
    pub(crate) fn pending(&self) -> Vec<Watcher<Event>> {
        self.pending
            .iter()
            .map(|pending| pending.watcher.clone())
            .collect()
    }

    /// Takes the pending firing of the watcher `name`: its event and its
    /// depth; None when none is pending – another runner took it.
    pub(crate) fn take(&mut self, name: &str) -> Option<(Event, usize)> {
        let at = self
            .pending
            .iter()
            .position(|pending| pending.watcher.name == name)?;
        let pending = self.pending.remove(at);
        Some((pending.watcher.event, pending.depth))
    }
}

thread_local! {
    /// The depth of the firing whose chain this thread runs; 0: none.
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// The depth of the firing whose chain runs on this thread; 0: none.
pub(crate) fn current_depth() -> usize {
    DEPTH.with(Cell::get)
}

/// Runs `chain` as the chain of a firing of `depth` on this thread – a
/// thread a firing's parallel group runs on is given its depth too.
pub(crate) fn within_depth<R>(depth: usize, chain: impl FnOnce() -> R) -> R {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            DEPTH.with(|current| current.set(self.0));
        }
    }
    let _restore = Restore(DEPTH.with(|current| current.replace(depth)));
    chain()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watcher(name: &'static str) -> Watcher<u32> {
        Watcher {
            name,
            event: name.len() as u32,
        }
    }

    // Scenario: two steps cover the total's watcher, one the shelf's: the
    // total is pending once, first, with the deeper of its two notes;
    // taken, it is gone – a second taker finds nothing.
    #[test]
    fn a_watcher_is_pending_once_with_its_deepest_note() {
        let mut watching = Watching::default();
        watching.note(vec![watcher("Tally::total")], 1);
        watching.note(vec![watcher("Shelf::count"), watcher("Tally::total")], 4);
        assert_eq!(
            watching.pending(),
            vec![watcher("Tally::total"), watcher("Shelf::count")]
        );
        assert_eq!(watching.take("Tally::total"), Some((12, 4)));
        assert_eq!(watching.take("Tally::total"), None);
        assert_eq!(watching.pending(), vec![watcher("Shelf::count")]);
    }

    // Scenario: a chain runs at its firing's depth and leaves the thread
    // as it was – also when it panics; another thread knows no firing.
    #[test]
    fn a_chain_runs_at_its_depth() {
        assert_eq!(current_depth(), 0);
        within_depth(3, || {
            assert_eq!(current_depth(), 3);
            let elsewhere = std::thread::spawn(current_depth);
            assert_eq!(elsewhere.join().ok(), Some(0));
        });
        assert_eq!(current_depth(), 0);
        let panicked = std::panic::catch_unwind(|| within_depth(5, || panic!("planned")));
        assert!(panicked.is_err());
        assert_eq!(current_depth(), 0);
    }
}
