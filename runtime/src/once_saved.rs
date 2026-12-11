//! Follow-ups that run once their step's change is saved
//! ([`amboss_core::FollowUp::OnceSaved`]): what a step may only say
//! after the store holds what it changed – "I have your items".
//!
//! **The rule.** Every step that changed a model counts the app state's
//! change number up; a write notes the number at its start, snapshots the
//! models after that and, landed, has saved everything up to the number it
//! noted. So a step's change is in the store once a write landed whose
//! noted number is at or above the step's. The runtime names the events
//! in the step's own continuation – after the step was counted, so the
//! number read there is at or above the step's – and keeps them until
//! such a write landed: never early, and at the latest with the next
//! write, which is due since that step's change is unsaved.
//!
//! **Never persisted.** The events wait in memory. A kill before the
//! write loses the step's change and the events with it.
//!
//! **A reloaded model.** A model a panicking step poisoned is reloaded
//! from the store and loses what was not saved – so everything that waits
//! is dropped, and so is what a step from before the reload names later
//! (a step tells the reloads it saw before its change, [`Reloads`]). A
//! write that landed while a changed model was poisoned left that model
//! out: it drops what waits instead of releasing it.
//!
//! **Where they run.** Released events run one after the other, in the
//! order named, each with all it leads to, outside any job run: on the
//! job thread's side ([`Runtime::start_jobs`](crate::Runtime::start_jobs)),
//! by [`Runtime::run_due_jobs`](crate::Runtime::run_due_jobs) and by
//! [`Runtime::flush_jobs`](crate::Runtime::flush_jobs) after its write –
//! not while the jobs are paused (a flush does not mind). A write on
//! another thread only makes them ready. With nothing unsaved and nothing
//! ready before them they follow their step at once, as its in-sequence
//! follow-ups.

use std::collections::VecDeque;

/// How many times a model was reloaded after a panic, or lost what it
/// had not saved, when a step read it – before its change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reloads(u64);

/// What became of the events a step named for once its change is saved.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Named<E> {
    /// Nothing is unsaved and nothing ready waits before them: they follow
    /// their step at once.
    AtOnce(Vec<E>),
    /// They wait for a write – or, saved already, for the ready ones
    /// before them.
    Kept,
    /// A model was reloaded since the step read the reloads: its change
    /// may be lost, the events are.
    Dropped,
}

/// The events that wait for a write, those a write released, and whether
/// one of them runs.
pub(crate) struct OnceSaved<E> {
    reloads: u64,
    /// Each step's events with the change number read when they were
    /// named, in the order named – the numbers never fall.
    waiting: VecDeque<(u64, Vec<E>)>,
    /// Released: their step's change is saved. In the order named.
    ready: VecDeque<E>,
    /// A runner took the ready events and has not ended.
    running: bool,
}

impl<E> Default for OnceSaved<E> {
    fn default() -> Self {
        Self {
            reloads: 0,
            waiting: VecDeque::new(),
            ready: VecDeque::new(),
            running: false,
        }
    }
}

impl<E> OnceSaved<E> {
    /// The reloads so far – what a step reads before its change.
    pub(crate) fn reloads(&self) -> Reloads {
        Reloads(self.reloads)
    }

    /// A step that read `seen` before its change names `events`, the app
    /// state's change number being `current` and everything up to `saved`
    /// in the store.
    pub(crate) fn name(
        &mut self,
        events: Vec<E>,
        seen: Reloads,
        current: u64,
        saved: u64,
    ) -> Named<E> {
        if seen != self.reloads() {
            return Named::Dropped;
        }
        if events.is_empty() {
            return Named::AtOnce(events);
        }
        if saved < current {
            self.waiting.push_back((current, events));
            return Named::Kept;
        }
        if self.running || !self.ready.is_empty() {
            self.ready.extend(events);
            return Named::Kept;
        }
        Named::AtOnce(events)
    }

    /// A write landed that noted `noted`: every step's events named at or
    /// below it are ready, in the order named. Whether any became ready.
    pub(crate) fn saved_through(&mut self, noted: u64) -> bool {
        let before = self.ready.len();
        while self
            .waiting
            .front()
            .is_some_and(|(named_at, _)| *named_at <= noted)
        {
            if let Some((_, events)) = self.waiting.pop_front() {
                self.ready.extend(events);
            }
        }
        self.ready.len() > before
    }

    /// A model lost what it had not saved: what waits is dropped, and what
    /// a step from before names later ([`Self::name`]). What is ready
    /// stays – its change is in the store.
    pub(crate) fn lost_unsaved(&mut self) {
        self.reloads += 1;
        let dropped: usize = self.waiting.drain(..).map(|(_, events)| events.len()).sum();
        if dropped > 0 {
            log::warn!(
                "{dropped} follow-up(s) that waited for the save are dropped: a model was reloaded"
            );
        }
    }

    /// A runner begins: true if there are ready events and no runner –
    /// the caller runs them ([`Self::next`]) until none is left.
    pub(crate) fn begin(&mut self) -> bool {
        let begins = !self.running && !self.ready.is_empty();
        self.running |= begins;
        begins
    }

    /// Whether a runner runs.
    pub(crate) fn is_running(&self) -> bool {
        self.running
    }

    /// The runner's next event; none left: the runner has ended.
    pub(crate) fn next(&mut self) -> Option<E> {
        let next = self.ready.pop_front();
        self.running = next.is_some();
        next
    }

    /// The runner ends with events left – the jobs were paused, or it
    /// failed: the next runner takes them.
    pub(crate) fn end(&mut self) {
        self.running = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{Named, OnceSaved};

    /// Runs every ready event, as a runner does; the events in order.
    fn run(book: &mut OnceSaved<u8>) -> Vec<u8> {
        let mut ran = Vec::new();
        if book.begin() {
            while let Some(event) = book.next() {
                ran.push(event);
            }
        }
        ran
    }

    // Scenario: three steps name events while changes are unsaved (the
    // change numbers 1, 2, 2). A write that noted 1 landed: the first
    // step's events are ready, in the order named, the others wait. A
    // write that noted 5 releases the rest, in the order named.
    #[test]
    fn a_write_releases_what_was_named_at_or_below_its_number_in_order() {
        let mut book = OnceSaved::default();
        let seen = book.reloads();
        assert_eq!(book.name(vec![1, 2], seen, 1, 0), Named::Kept);
        assert_eq!(book.name(vec![3], seen, 2, 0), Named::Kept);
        assert_eq!(book.name(vec![4], seen, 2, 0), Named::Kept);
        assert!(run(&mut book).is_empty(), "nothing saved: nothing runs");

        assert!(book.saved_through(1));
        assert_eq!(run(&mut book), [1, 2]);
        assert!(!book.saved_through(1), "nothing more at that number");
        assert!(book.saved_through(5));
        assert_eq!(run(&mut book), [3, 4]);
    }

    // Scenario: nothing is unsaved when a step names its events: they
    // follow at once. No event named is nothing to keep.
    #[test]
    fn with_nothing_unsaved_the_events_follow_at_once() {
        let mut book = OnceSaved::default();
        let seen = book.reloads();
        assert_eq!(book.name(vec![7], seen, 3, 3), Named::AtOnce(vec![7]));
        assert_eq!(book.name(Vec::new(), seen, 4, 3), Named::AtOnce(Vec::new()));
        assert!(!book.begin(), "nothing was kept");
    }

    // Scenario: a step's events are ready and not run yet – or their
    // runner is at them – when a later step names events with nothing
    // unsaved: they do not overtake, they are ready behind the others.
    #[test]
    fn events_named_with_nothing_unsaved_do_not_overtake_the_ready_ones() {
        let mut book = OnceSaved::default();
        let seen = book.reloads();
        book.name(vec![1], seen, 1, 0);
        book.saved_through(1);
        assert_eq!(book.name(vec![2], seen, 1, 1), Named::Kept, "one is ready");
        assert!(book.begin());
        assert!(!book.begin(), "one runner at a time");
        assert_eq!(book.next(), Some(1));
        assert_eq!(book.name(vec![3], seen, 1, 1), Named::Kept, "one runs");
        assert_eq!(
            (book.next(), book.next(), book.next()),
            (Some(2), Some(3), None)
        );
        assert!(!book.is_running());
        assert_eq!(book.name(vec![4], seen, 1, 1), Named::AtOnce(vec![4]));
    }

    // Scenario: a model is reloaded after a panic. What waited is
    // dropped; what was ready stays – its change is saved; a step from
    // before the reload that names its events only now is dropped too,
    // whatever is saved; a step from after it is kept as any.
    #[test]
    fn a_reload_drops_what_waited_and_what_a_step_from_before_names_later() {
        let mut book = OnceSaved::default();
        let before = book.reloads();
        book.name(vec![1], before, 1, 0);
        book.saved_through(1);
        book.name(vec![2], before, 2, 1);
        book.lost_unsaved();
        assert_eq!(book.name(vec![3], before, 3, 1), Named::Dropped);
        assert_eq!(book.name(vec![4], before, 3, 3), Named::Dropped);
        let after = book.reloads();
        assert_eq!(book.name(vec![5], after, 3, 1), Named::Kept);
        assert!(book.saved_through(3));
        assert_eq!(run(&mut book), [1, 5]);
    }

    // Scenario: the jobs are paused while a runner is at the ready
    // events: it ends with events left, and the next runner takes them.
    #[test]
    fn a_runner_that_ends_early_leaves_the_rest_to_the_next() {
        let mut book = OnceSaved::default();
        let seen = book.reloads();
        book.name(vec![1, 2], seen, 1, 0);
        book.saved_through(1);
        assert!(book.begin());
        assert_eq!(book.next(), Some(1));
        book.end();
        assert_eq!(run(&mut book), [2]);
    }
}
