//! A call: one capability method the domain asked for, run by the runtime
//! off every model lock. Its kind is declared on the method
//! (`#[effect(read)]`, `#[effect(write)]`, `#[effect(action)]`); the
//! generated dispatch runs it through the function of its kind here, so
//! every kind keeps its promise whatever the capability does:
//!
//! - a **read** changes nothing outside: retried if declared, given up
//!   after its timeout, its result a [`ReadEnd`];
//! - an **action** happens once: never retried, at most one in flight per
//!   id ([`ActionsInFlight`]), and it always ends – its result an
//!   [`ActionEnd`], also after a panic or a timeout;
//! - a **write** runs inside a job run only and hands back the method's
//!   own result: the run decides what a failure means.

use std::collections::HashSet;
use std::hash::Hash;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::time::Duration;

use parking_lot::Mutex;

/// Why a call ended without its method's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallFault {
    /// The declared `timeout` passed; the late result is dropped.
    TimedOut,
    /// The capability panicked.
    Panicked,
    /// An action: the same action is in flight on this id, this one was
    /// not run.
    AlreadyRunning,
}

/// How a read ended. `R` is the method's own result (`Result<Ok, Err>`),
/// the last attempt's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadEnd<R> {
    Returned(R),
    /// The declared `timeout` passed; the late result is dropped.
    TimedOut,
    /// The capability panicked.
    Panicked,
}

impl<R> ReadEnd<R> {
    /// The method's result; None: the read timed out or panicked.
    pub fn returned(self) -> Option<R> {
        match self {
            ReadEnd::Returned(result) => Some(result),
            ReadEnd::TimedOut | ReadEnd::Panicked => None,
        }
    }

    /// The method's result, or what `fault` makes of a timeout or a panic
    /// – usually the method's own error: `read.returned_or_else(|fault|
    /// Err(MyError::NotRead(fault)))`.
    pub fn returned_or_else(self, fault: impl FnOnce(CallFault) -> R) -> R {
        match self {
            ReadEnd::Returned(result) => result,
            ReadEnd::TimedOut => fault(CallFault::TimedOut),
            ReadEnd::Panicked => fault(CallFault::Panicked),
        }
    }
}

/// How an action ended – it always does. `R` is the method's own result:
/// done, failed or refused are told apart there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionEnd<R> {
    Returned(R),
    /// The declared `timeout` passed; the late result is dropped and the
    /// id is free again.
    TimedOut,
    /// The capability panicked.
    Panicked,
    /// The same action is in flight on this id: this one was not run.
    AlreadyRunning,
}

impl<R> ActionEnd<R> {
    /// The method's result; None: the action timed out, panicked or was
    /// not run.
    pub fn returned(self) -> Option<R> {
        match self {
            ActionEnd::Returned(result) => Some(result),
            ActionEnd::TimedOut | ActionEnd::Panicked | ActionEnd::AlreadyRunning => None,
        }
    }

    /// The method's result, or what `fault` makes of the action not
    /// having one.
    pub fn returned_or_else(self, fault: impl FnOnce(CallFault) -> R) -> R {
        match self {
            ActionEnd::Returned(result) => result,
            ActionEnd::TimedOut => fault(CallFault::TimedOut),
            ActionEnd::Panicked => fault(CallFault::Panicked),
            ActionEnd::AlreadyRunning => fault(CallFault::AlreadyRunning),
        }
    }
}

/// The actions in flight: a method and the id it was asked for
/// (`#[effect(action, by_id = product)]`; without `by_id` the method has
/// one id). The runtime keeps one per app.
#[derive(Debug, Default)]
pub struct ActionsInFlight {
    running: Mutex<HashSet<(&'static str, u64)>>,
}

impl ActionsInFlight {
    /// Takes `action`'s place for `id` – one value, or a tuple for a
    /// composite id; None: it is in flight. The place is given back when
    /// the guard drops, whatever happened to the action.
    pub fn begin(&self, action: &'static str, id: &impl Hash) -> Option<ActionInFlight<'_>> {
        let mut hasher = std::hash::DefaultHasher::new();
        id.hash(&mut hasher);
        let key = (action, std::hash::Hasher::finish(&hasher));
        let free = self.running.lock().insert(key);
        free.then(|| ActionInFlight { actions: self, key })
    }
}

/// An action's place while it runs ([`ActionsInFlight::begin`]).
#[derive(Debug)]
pub struct ActionInFlight<'actions> {
    actions: &'actions ActionsInFlight,
    key: (&'static str, u64),
}

impl Drop for ActionInFlight<'_> {
    fn drop(&mut self) {
        self.actions.running.lock().remove(&self.key);
    }
}

/// A read, tried once.
pub fn read_once<R>(call: impl FnOnce() -> R) -> ReadEnd<R> {
    catch_unwind(AssertUnwindSafe(call)).map_or(ReadEnd::Panicked, ReadEnd::Returned)
}

/// A read, tried again up to `retries` times after it answered an error,
/// `pause` before each; a panic is not tried again.
pub fn read<T, E>(
    retries: u32,
    pause: Duration,
    mut call: impl FnMut() -> Result<T, E>,
) -> ReadEnd<Result<T, E>> {
    let mut left = retries;
    loop {
        match read_once(&mut call) {
            ReadEnd::Returned(Err(_)) if left > 0 => {
                left -= 1;
                std::thread::sleep(pause);
            }
            end => return end,
        }
    }
}

/// [`read`], given up `timeout` after it started (all tries together): it
/// runs on a thread of its own, which is left to finish – its late result
/// is dropped.
pub fn read_within<T, E>(
    timeout: Duration,
    retries: u32,
    pause: Duration,
    call: impl FnMut() -> Result<T, E> + Send + 'static,
) -> ReadEnd<Result<T, E>>
where
    T: Send + 'static,
    E: Send + 'static,
{
    within(timeout, move || read(retries, pause, call)).unwrap_or(ReadEnd::TimedOut)
}

/// An action: run once, and it always ends.
pub fn act<R>(call: impl FnOnce() -> R) -> ActionEnd<R> {
    catch_unwind(AssertUnwindSafe(call)).map_or(ActionEnd::Panicked, ActionEnd::Returned)
}

/// [`act`], given up `timeout` after it started: it runs on a thread of
/// its own, which is left to finish – its late result is dropped.
pub fn act_within<R: Send + 'static>(
    timeout: Duration,
    call: impl FnOnce() -> R + Send + 'static,
) -> ActionEnd<R> {
    within(timeout, move || act(call)).unwrap_or(ActionEnd::TimedOut)
}

/// `call` on a thread of its own; None: it did not end within `timeout`.
/// Where no thread can be started it runs here, without the timeout.
fn within<R: Send + 'static>(
    timeout: Duration,
    call: impl FnOnce() -> R + Send + 'static,
) -> Option<R> {
    let (ended, end) = mpsc::channel();
    // The call is taken out of the option on the thread; left in it when
    // the thread could not be started.
    let call = std::sync::Arc::new(Mutex::new(Some(call)));
    let on_thread = std::sync::Arc::clone(&call);
    let started = std::thread::Builder::new()
        .name("call".to_string())
        .spawn(move || {
            if let Some(call) = on_thread.lock().take() {
                // The receiver is gone once the timeout passed.
                let _ = ended.send(call());
            }
        });
    match started {
        Ok(_) => end.recv_timeout(timeout).ok(),
        Err(error) => {
            log::warn!(
                "a call's thread could not be started, it runs without its timeout: {error}"
            );
            let call = call.lock().take();
            call.map(|call| call())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use super::*;

    // Scenario: a listing fails twice, then answers: declared with two
    // retries it is tried three times and its answer returned; declared
    // with one, the second failure is its result.
    #[test]
    fn a_read_is_retried_as_declared() {
        let listing = |tries: &AtomicU32| {
            if tries.fetch_add(1, Ordering::SeqCst) < 2 {
                Err("busy")
            } else {
                Ok(7)
            }
        };
        let tries = AtomicU32::new(0);
        assert_eq!(
            read(2, Duration::ZERO, || listing(&tries)),
            ReadEnd::Returned(Ok(7))
        );
        assert_eq!(tries.load(Ordering::SeqCst), 3);
        let tries = AtomicU32::new(0);
        assert_eq!(
            read(1, Duration::ZERO, || listing(&tries)),
            ReadEnd::Returned(Err("busy"))
        );
        assert_eq!(tries.load(Ordering::SeqCst), 2);
    }

    // Scenario: a read whose capability panics ends as panicked, and is
    // not tried again though retries are declared.
    #[test]
    fn a_read_that_panics_ends_and_is_not_retried() {
        let tries = AtomicU32::new(0);
        let end = read(3, Duration::ZERO, || -> Result<u8, &str> {
            tries.fetch_add(1, Ordering::SeqCst);
            panic!("the capability's planned panic")
        });
        assert_eq!(end, ReadEnd::Panicked);
        assert_eq!(tries.load(Ordering::SeqCst), 1);
    }

    // Scenario: a probe hangs for a second, its timeout is 50 ms: the
    // read ends as timed out after about that long, not after the second.
    #[test]
    fn a_read_past_its_timeout_ends_timed_out() {
        let started = Instant::now();
        let end = read_within(Duration::from_millis(50), 0, Duration::ZERO, || {
            std::thread::sleep(Duration::from_secs(1));
            Ok::<u8, &str>(1)
        });
        assert_eq!(end, ReadEnd::TimedOut);
        assert!(started.elapsed() < Duration::from_millis(800));
    }

    // Scenario: a purchase panics inside the store: the action still has
    // a result. One that returns hands back the store's own answer.
    #[test]
    fn an_action_that_panics_still_has_a_result() {
        let end: ActionEnd<u8> = act(|| panic!("the store's planned panic"));
        assert_eq!(end, ActionEnd::Panicked);
        assert_eq!(act(|| "bought"), ActionEnd::Returned("bought"));
    }

    // Scenario: a consent dialog stays open for a second, the action's
    // timeout is 50 ms: it ends as timed out, and what the dialog answers
    // later is dropped.
    #[test]
    fn an_action_timed_out_gets_its_result_and_the_late_one_is_dropped() {
        let end = act_within(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_secs(1));
            "deleted"
        });
        assert_eq!(end, ActionEnd::TimedOut);
        assert_eq!(
            act_within(Duration::from_secs(5), || "deleted"),
            ActionEnd::Returned("deleted")
        );
    }

    // Scenario: a purchase of one product is in flight: a second request
    // for it finds the place taken, one for another product does not; when
    // the first ended – its guard dropped – the product is free again. An
    // id of several values is taken as a whole.
    #[test]
    fn an_action_in_flight_holds_its_id_until_it_ends() {
        let actions = ActionsInFlight::default();
        let first = actions.begin("StoreEffects::purchase", &"unlock");
        assert!(first.is_some());
        assert!(actions.begin("StoreEffects::purchase", &"unlock").is_none());
        assert!(actions.begin("StoreEffects::purchase", &"tip").is_some());
        assert!(actions.begin("StoreEffects::restore", &"unlock").is_some());
        drop(first);
        assert!(actions.begin("StoreEffects::purchase", &"unlock").is_some());
        let page = actions.begin("FileEffects::export", &("list", 3));
        assert!(actions.begin("FileEffects::export", &("list", 3)).is_none());
        assert!(actions.begin("FileEffects::export", &("list", 4)).is_some());
        drop(page);
    }

    // Scenario: a read's fault is turned into the method's own error.
    #[test]
    fn a_fault_becomes_what_the_domain_makes_of_it() {
        let timed_out: ReadEnd<Result<u8, String>> = ReadEnd::TimedOut;
        assert_eq!(
            timed_out.returned_or_else(|fault| Err(format!("{fault:?}"))),
            Err("TimedOut".to_string())
        );
        assert_eq!(ReadEnd::Returned(3).returned(), Some(3));
        let running: ActionEnd<u8> = ActionEnd::AlreadyRunning;
        assert_eq!(running.returned(), None);
    }
}
