//! The wakes in memory, for tests: the system's turn is the test's
//! ([`MockBackgroundWake::fire_due`]), which hands the platform events on as
//! the app's. Clones are one mock: the test keeps a handle beside the one
//! it gives the app.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::{BackgroundWakeEffects, BackgroundWakeError, BackgroundWakeEvent};

#[derive(Debug, Default)]
struct Wakes {
    /// Each name's wake, by its time.
    armed: BTreeMap<String, i64>,
    /// The names whose wake came, until the app arms the next or cancels.
    held: BTreeSet<String>,
    /// A platform that wakes no app at a time ([`MockBackgroundWake::unsupported`]).
    unsupported: bool,
    /// The next call fails with it, once.
    next_failure: Option<BackgroundWakeError>,
    /// Every call fails with it until the failures are cleared.
    failing: Option<BackgroundWakeError>,
}

impl Wakes {
    /// The failure a call meets, if any – a planned one taken.
    fn failure(&mut self) -> Option<BackgroundWakeError> {
        if self.unsupported {
            return Some(BackgroundWakeError::NotSupported(
                "the mock plays a platform without wakes".to_string(),
            ));
        }
        self.next_failure.take().or_else(|| self.failing.clone())
    }
}

/// [`BackgroundWakeEffects`] in memory: a wake armed is kept by its name
/// and time ([`Self::armed`]) until the test lets the system's turn come
/// ([`Self::fire_due`]) – then it comes once, is armed no more, and is held
/// ([`Self::held`]) until the app arms that name's next wake or cancels it.
/// The inexactness is the test's: a wake comes at whatever later time the
/// test fires. A call fails on request ([`Self::fail_next_call`],
/// [`Self::fail_calls`]) and changes nothing then; [`Self::unsupported`]
/// plays iOS.
#[derive(Debug, Default, Clone)]
pub struct MockBackgroundWake {
    wakes: Arc<Mutex<Wakes>>,
}

impl MockBackgroundWake {
    /// A platform that wakes no app at a time it names (iOS, macOS): every
    /// call answers [`BackgroundWakeError::NotSupported`].
    pub fn unsupported() -> Self {
        let mock = Self::default();
        mock.wakes().unsupported = true;
        mock
    }

    /// The mock's state stays usable after a test thread panicked holding
    /// it.
    fn wakes(&self) -> MutexGuard<'_, Wakes> {
        self.wakes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The wakes armed now: each name with its time.
    pub fn armed(&self) -> BTreeMap<String, i64> {
        self.wakes().armed.clone()
    }

    /// The names whose wake came and whose hold the app has not ended yet –
    /// by arming the name's next wake or cancelling it.
    pub fn held(&self) -> BTreeSet<String> {
        self.wakes().held.clone()
    }

    /// The system's turn at `now_ms`: every wake armed at or before it
    /// comes – once, it is armed no more and held from now on –, as the
    /// platform event the test hands on as the app's, the earliest first.
    pub fn fire_due(&self, now_ms: i64) -> Vec<BackgroundWakeEvent> {
        let mut wakes = self.wakes();
        let mut due: Vec<(i64, String)> = wakes
            .armed
            .iter()
            .filter(|(_, at_ms)| **at_ms <= now_ms)
            .map(|(name, at_ms)| (*at_ms, name.clone()))
            .collect();
        due.sort();
        due.into_iter()
            .map(|(_, name)| {
                wakes.armed.remove(&name);
                wakes.held.insert(name.clone());
                BackgroundWakeEvent::Woke { name }
            })
            .collect()
    }

    /// The next call – an arming or a cancel – fails with `error`, once,
    /// and changes nothing: [`BackgroundWakeError::Failed`] for one that may
    /// pass.
    pub fn fail_next_call(&self, error: BackgroundWakeError) {
        self.wakes().next_failure = Some(error);
    }

    /// Every call fails with `error` until [`Self::clear_failures`], and
    /// changes nothing.
    pub fn fail_calls(&self, error: BackgroundWakeError) {
        self.wakes().failing = Some(error);
    }

    /// No planned failure is left: the calls work again.
    pub fn clear_failures(&self) {
        let mut wakes = self.wakes();
        wakes.next_failure = None;
        wakes.failing = None;
    }
}

impl BackgroundWakeEffects for MockBackgroundWake {
    fn wake_at(&self, name: String, at_ms: i64) -> Result<(), BackgroundWakeError> {
        let mut wakes = self.wakes();
        if let Some(error) = wakes.failure() {
            return Err(error);
        }
        wakes.held.remove(&name);
        wakes.armed.insert(name, at_ms);
        Ok(())
    }

    fn cancel_wake(&self, name: String) -> Result<(), BackgroundWakeError> {
        let mut wakes = self.wakes();
        if let Some(error) = wakes.failure() {
            return Err(error);
        }
        wakes.held.remove(&name);
        wakes.armed.remove(&name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: i64 = 3_600_000;

    fn woke(name: &str) -> BackgroundWakeEvent {
        BackgroundWakeEvent::Woke {
            name: name.to_string(),
        }
    }

    // Scenario: an app arms its hourly wake at 10:00 for 11:00. Nothing
    // comes before 11:00; at 11:04 (the system late) it comes once – armed
    // no more, held –, and a later turn brings nothing. The app arms the
    // next for 12:04: the hold ends, the new wake stands.
    #[test]
    fn a_wake_comes_once_at_or_after_its_time_and_is_held_until_the_next() {
        let app = MockBackgroundWake::default();
        let test = app.clone();
        let ten = 10 * HOUR_MS;

        app.wake_at("static".into(), ten + HOUR_MS).unwrap();
        assert_eq!(
            test.armed(),
            BTreeMap::from([("static".into(), ten + HOUR_MS)])
        );
        assert_eq!(test.fire_due(ten + HOUR_MS - 1), vec![]);

        let late = ten + HOUR_MS + 4 * 60_000;
        assert_eq!(test.fire_due(late), vec![woke("static")]);
        assert!(test.armed().is_empty());
        assert_eq!(test.held(), BTreeSet::from(["static".to_string()]));
        assert_eq!(test.fire_due(late + HOUR_MS), vec![]);

        app.wake_at("static".into(), late + HOUR_MS).unwrap();
        assert!(test.held().is_empty());
        assert_eq!(
            test.armed(),
            BTreeMap::from([("static".into(), late + HOUR_MS)])
        );
    }

    // Scenario: two names are two wakes. Arming `static` again replaces its
    // time; cancelling `retry` leaves `static`; a cancel of a name never
    // armed is no error. A turn past both brings the earliest first, and a
    // cancel ends a hold as an arming does.
    #[test]
    fn each_name_is_a_wake_of_its_own() {
        let wakes = MockBackgroundWake::default();
        wakes.wake_at("static".into(), 500).unwrap();
        wakes.wake_at("static".into(), 300).unwrap();
        wakes.wake_at("retry".into(), 200).unwrap();
        wakes.cancel_wake("retry".into()).unwrap();
        wakes.cancel_wake("never".into()).unwrap();
        assert_eq!(wakes.armed(), BTreeMap::from([("static".into(), 300)]));

        wakes.wake_at("retry".into(), 400).unwrap();
        assert_eq!(wakes.fire_due(1_000), vec![woke("static"), woke("retry")]);
        wakes.cancel_wake("static".into()).unwrap();
        assert_eq!(wakes.held(), BTreeSet::from(["retry".to_string()]));
    }

    // Scenario: the alarm service refuses once – the arming fails and
    // changes nothing: the wake armed before stands, the hold goes on; the
    // next arming lands. Refused until cleared, every call fails; cleared,
    // they land again.
    #[test]
    fn a_failed_call_changes_nothing() {
        let wakes = MockBackgroundWake::default();
        let busy = || BackgroundWakeError::Failed("busy".into());
        wakes.wake_at("static".into(), 100).unwrap();
        assert_eq!(wakes.fire_due(100), vec![woke("static")]);
        wakes.wake_at("static".into(), 200).unwrap();
        assert_eq!(wakes.fire_due(200), vec![woke("static")]);

        wakes.fail_next_call(busy());
        assert_eq!(wakes.wake_at("static".into(), 300), Err(busy()));
        assert!(wakes.armed().is_empty());
        assert_eq!(wakes.held(), BTreeSet::from(["static".to_string()]));
        wakes.wake_at("static".into(), 300).unwrap();
        assert!(wakes.held().is_empty());

        wakes.fail_calls(busy());
        assert_eq!(wakes.cancel_wake("static".into()), Err(busy()));
        assert_eq!(wakes.wake_at("static".into(), 400), Err(busy()));
        assert_eq!(wakes.armed(), BTreeMap::from([("static".into(), 300)]));
        wakes.clear_failures();
        wakes.cancel_wake("static".into()).unwrap();
        assert!(wakes.armed().is_empty());
        assert!(!busy().is_lasting());
    }

    // Scenario: the app runs where no app is woken at a time (iOS): every
    // call answers NotSupported, a failure that lasts – the app stops
    // arming –, and nothing is armed.
    #[test]
    fn a_platform_without_wakes_refuses_every_call_for_good() {
        let wakes = MockBackgroundWake::unsupported();
        let armed = wakes.wake_at("static".into(), 100);
        assert!(
            armed.as_ref().is_err_and(BackgroundWakeError::is_lasting),
            "{armed:?}"
        );
        let cancelled = wakes.cancel_wake("static".into());
        assert!(cancelled.is_err_and(|error| error.is_lasting()));
        assert!(wakes.armed().is_empty());
        assert_eq!(wakes.fire_due(i64::MAX), vec![]);
    }
}
