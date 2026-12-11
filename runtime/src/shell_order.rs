//! The order the shell emitted its ordered events in (`#[ordered]`,
//! [`amboss_core::CoreEvent::ordered_on`]): the events of one order key
//! run one after the other in that order, whatever thread each step runs
//! on.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use amboss_core::Core;
use parking_lot::{Condvar, Mutex};

/// Per order key: the ordered events received so far, the last up to which all
/// ran, the ones past it that ran early (dropped unrun), the last received
/// with its supersedable command, and the turns superseded – followed at
/// once by the same command on their key.
pub(crate) struct OrderBook<K> {
    counts: Mutex<Counts<K>>,
    turn_passed: Condvar,
}

struct Counts<K> {
    received: HashMap<K, u64>,
    ran: HashMap<K, u64>,
    ran_early: HashMap<K, BTreeSet<u64>>,
    last: HashMap<K, (u64, Option<&'static str>)>,
    superseded: HashSet<(K, u64)>,
}

impl<K: Copy + Eq + Hash> Counts<K> {
    fn passed(&self, key: K, number: u64) -> bool {
        number <= self.ran.get(&key).copied().unwrap_or_default()
            || self
                .ran_early
                .get(&key)
                .is_some_and(|early| early.contains(&number))
    }
}

impl<K: Copy + Eq + Hash> Default for OrderBook<K> {
    fn default() -> Self {
        Self {
            counts: Mutex::new(Counts {
                received: HashMap::new(),
                ran: HashMap::new(),
                ran_early: HashMap::new(),
                last: HashMap::new(),
                superseded: HashSet::new(),
            }),
            turn_passed: Condvar::new(),
        }
    }
}

impl<K: Copy + Eq + Hash> OrderBook<K> {
    /// The next number on `key`, in the order this is called. `command`:
    /// the event's command if it may be superseded – the key's previous
    /// turn, not yet run and of the same supersedable command, is then
    /// superseded by this one.
    pub(crate) fn take_number(self: &Arc<Self>, key: K, command: Option<&'static str>) -> Turn<K> {
        let mut counts = self.counts.lock();
        let received = counts.received.entry(key).or_default();
        *received += 1;
        let number = *received;
        if let Some((previous, Some(previous_command))) = counts.last.insert(key, (number, command))
            && command == Some(previous_command)
            && !counts.passed(key, previous)
        {
            counts.superseded.insert((key, previous));
        }
        Turn {
            book: Arc::clone(self),
            key,
            number,
        }
    }

    /// Waits until every event received before `turn` on its key ran;
    /// whether a later one superseded it meanwhile.
    fn wait(&self, turn: &Turn<K>) -> bool {
        let mut counts = self.counts.lock();
        while counts.ran.get(&turn.key).copied().unwrap_or_default() + 1 < turn.number {
            self.turn_passed.wait(&mut counts);
        }
        counts.superseded.remove(&(turn.key, turn.number))
    }

    /// `number` ran: the key's count moves on over every number that
    /// ran in a row; one past a gap waits there until the gap closes.
    fn pass(&self, key: K, number: u64) {
        let mut counts = self.counts.lock();
        counts.superseded.remove(&(key, number));
        let Counts { ran, ran_early, .. } = &mut *counts;
        let ran = ran.entry(key).or_default();
        let early = ran_early.entry(key).or_default();
        early.insert(number);
        while early.remove(&(*ran + 1)) {
            *ran += 1;
        }
        self.turn_passed.notify_all();
    }
}

/// An ordered event's place on its key. Dropped – the event ran, failed,
/// panicked, or was never run – it lets the next one go: no turn is lost.
pub(crate) struct Turn<K: Copy + Eq + Hash> {
    book: Arc<OrderBook<K>>,
    key: K,
    number: u64,
}

impl<K: Copy + Eq + Hash> Turn<K> {
    /// Waits until the key's events received before this one ran; true: a
    /// later event superseded this one – it is not to run.
    pub(crate) fn wait(&self) -> bool {
        self.book.wait(self)
    }
}

impl<K: Copy + Eq + Hash> Drop for Turn<K> {
    fn drop(&mut self) {
        self.book.pass(self.key, self.number);
    }
}

/// An event as the runtime received it ([`crate::Runtime::receive`],
/// [`crate::Runtime::receive_event`] its bytes): an ordered one with its turn – its
/// place on its key, its ticket number. Call its command with
/// [`crate::Runtime::call_command`]; dropped uncalled, it lets the next one
/// go.
pub struct Received<A: Core> {
    pub(crate) event: A::Event,
    pub(crate) turn: Option<Turn<amboss_core::OrderKey>>,
}

impl<A: Core> std::fmt::Debug for Received<A> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Received")
            .field("event", &self.event)
            .field("number", &self.turn.as_ref().map(|turn| turn.number))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::OrderBook;

    // Scenario: three numbers taken on one key run in that order though
    // their threads start in reverse; another key's turn never waits.
    #[test]
    fn turns_run_in_the_order_taken() {
        let book = Arc::new(OrderBook::<u8>::default());
        let turns: Vec<_> = (0..3).map(|_| book.take_number(1, None)).collect();
        let other = book.take_number(2, None);
        let last = Arc::new(AtomicU64::new(0));
        std::thread::scope(|scope| {
            for turn in turns.into_iter().rev() {
                let last = Arc::clone(&last);
                scope.spawn(move || {
                    turn.wait();
                    let ran = last.fetch_add(1, Ordering::SeqCst) + 1;
                    assert_eq!(ran, turn.number, "in the order taken");
                });
                std::thread::sleep(Duration::from_millis(20));
            }
            other.wait();
        });
        assert_eq!(last.load(Ordering::SeqCst), 3);
    }

    // Scenario: the second of three turns is dropped unrun while the first
    // still runs: the third waits for the first all the same – a turn
    // passed out of order lets no later one jump the queue.
    #[test]
    fn a_turn_passed_out_of_order_lets_none_jump_the_queue() {
        let book = Arc::new(OrderBook::<u8>::default());
        let first = book.take_number(1, None);
        let lost = book.take_number(1, None);
        let third = book.take_number(1, None);
        drop(lost);
        let ran = AtomicU64::new(0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                third.wait();
                ran.store(1, Ordering::SeqCst);
            });
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(ran.load(Ordering::SeqCst), 0, "the first still runs");
            drop(first);
        });
        assert_eq!(ran.load(Ordering::SeqCst), 1);
    }

    // Scenario: a burst of one supersedable command on a key – a slider
    // dragged –: each turn the same command follows at once on its key is
    // superseded, only the last runs; another key's turns between them
    // change nothing. One followed by another command (a pin), and an
    // unmarked command, run.
    #[test]
    fn a_turn_followed_at_once_by_the_same_command_is_superseded() {
        let book = Arc::new(OrderBook::<u8>::default());
        let slide = Some("slide");
        let mut turns = vec![book.take_number(1, slide)];
        let other_key = book.take_number(2, slide);
        turns.extend([
            book.take_number(1, slide),
            book.take_number(1, slide),
            book.take_number(1, None),
            book.take_number(1, slide),
            book.take_number(1, None),
            book.take_number(1, None),
        ]);
        let superseded: Vec<bool> = turns
            .into_iter()
            .map(|turn| {
                let superseded = turn.wait();
                drop(turn);
                superseded
            })
            .collect();
        assert_eq!(superseded, [true, true, false, false, false, false, false]);
        assert!(!other_key.wait(), "the last on its key");
    }

    // Scenario: a turn dropped unrun – its event never reached a step –
    // lets the next one go.
    #[test]
    fn a_turn_dropped_unrun_lets_the_next_go() {
        let book = Arc::new(OrderBook::<u8>::default());
        let lost = book.take_number(1, None);
        let next = book.take_number(1, None);
        drop(lost);
        next.wait();
    }
}
