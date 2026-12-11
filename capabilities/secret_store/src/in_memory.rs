//! Secrets in memory, for tests, CLIs and hosts without a platform store.
//! The presence check answers what [`InMemorySecretStore::answer_presence`]
//! set — "confirmed" until then. A test kills the app in the middle of a
//! put ([`InMemorySecretStore::kill_in_next_put`]) and locks the phone
//! ([`InMemorySecretStore::set_locked`]).

use crate::stored_names::device_secret_name;
use crate::{SecretStore, SecretStoreError};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

pub struct InMemorySecretStore {
    stored: Mutex<Stored>,
    presence_confirmed: AtomicBool,
    device_secure: AtomicBool,
    /// Whether the phone is not unlocked since it started.
    locked: AtomicBool,
}

#[derive(Default)]
struct Stored {
    /// The secrets kept on this phone alone.
    device: HashMap<String, Vec<u8>>,
    app: App,
}

/// The app that calls the store.
#[derive(Default)]
enum App {
    #[default]
    Running,
    /// It is killed in the next put of `name`.
    Doomed {
        name: String,
        kill: Kill,
    },
    Killed,
}

/// Where in a put the app is killed
/// ([`InMemorySecretStore::kill_in_next_put`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kill {
    /// Before it took effect.
    Before,
    /// After it took effect; the app never heard of it.
    After,
}

impl Default for InMemorySecretStore {
    fn default() -> Self {
        Self {
            stored: Mutex::default(),
            presence_confirmed: AtomicBool::new(true),
            device_secure: AtomicBool::new(true),
            locked: AtomicBool::new(false),
        }
    }
}

impl InMemorySecretStore {
    /// What the presence check answers from now on: `false` = the user
    /// declined.
    pub fn answer_presence(&self, confirmed: bool) {
        self.presence_confirmed.store(confirmed, Ordering::SeqCst);
    }

    /// Whether the phone reports a screen lock from now on — locked until
    /// then.
    pub fn answer_device_secure(&self, secure: bool) {
        self.device_secure.store(secure, Ordering::SeqCst);
    }

    /// Locks the phone or unlocks it. Locked, it is not unlocked since it
    /// started: the secrets kept on it alone are [`SecretStoreError::Locked`]
    /// – nothing is read, put or deleted.
    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }

    /// The app is killed in the next put of `name`. A put replaces in one
    /// step, so the old secret stands then, whole, or the new
    /// one. That put and every call after it are an error, until
    /// [`Self::start_again`].
    pub fn kill_in_next_put(&self, name: impl Into<String>, kill: Kill) {
        if let Ok(mut stored) = self.stored.lock() {
            stored.app = App::Doomed {
                name: name.into(),
                kill,
            };
        }
    }

    /// The app is started again: calls are answered, a kill that was planned
    /// is not.
    pub fn start_again(&self) {
        if let Ok(mut stored) = self.stored.lock() {
            stored.app = App::Running;
        }
    }

    /// What is stored on this phone alone, to an app that was not killed,
    /// for a call about `name` – refused, as `refused` makes it, where `name`
    /// is no file's.
    fn device(
        &self,
        name: &str,
        refused: impl FnOnce(String, String) -> SecretStoreError,
    ) -> Result<MutexGuard<'_, Stored>, SecretStoreError> {
        device_secret_name(name).map_err(|reason| refused(name.to_string(), reason))?;
        let stored = self.stored()?;
        match self.locked.load(Ordering::SeqCst) {
            true => Err(SecretStoreError::Locked {
                name: name.to_string(),
                reason: "the phone is not unlocked since it started".to_string(),
            }),
            false => Ok(stored),
        }
    }

    /// What is stored, to an app that was not killed.
    fn stored(&self) -> Result<MutexGuard<'_, Stored>, SecretStoreError> {
        let stored = self.stored.lock().map_err(|_| {
            SecretStoreError::Unavailable("the in-memory store's lock was poisoned".to_string())
        })?;
        match stored.app {
            App::Killed => Err(killed()),
            App::Running | App::Doomed { .. } => Ok(stored),
        }
    }
}

fn killed() -> SecretStoreError {
    SecretStoreError::Unavailable("the app was killed".to_string())
}

impl SecretStore for InMemorySecretStore {
    fn device_secret_put(&self, name: String, bytes: Vec<u8>) -> Result<(), SecretStoreError> {
        let stored = self.device(&name, |name, reason| SecretStoreError::Store {
            name,
            reason,
        })?;
        put(stored, name, bytes)
    }

    fn device_secret_get(&self, name: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let stored = self.device(&name, |name, reason| SecretStoreError::Read {
            name,
            reason,
        })?;
        Ok(stored.device.get(&name).cloned())
    }

    fn device_secret_delete(&self, name: String) -> Result<(), SecretStoreError> {
        let refused = |name, reason| SecretStoreError::Delete { name, reason };
        self.device(&name, refused)?.device.remove(&name);
        Ok(())
    }

    fn require_user_presence(&self, _reason: String) -> Result<bool, SecretStoreError> {
        let _app = self.stored()?;
        Ok(self.presence_confirmed.load(Ordering::SeqCst))
    }

    fn is_device_secure(&self) -> Result<bool, SecretStoreError> {
        let _app = self.stored()?;
        Ok(self.device_secure.load(Ordering::SeqCst))
    }
}

/// Puts `bytes` under `name` – killed there where the test planned it.
fn put(
    mut stored: MutexGuard<'_, Stored>,
    name: String,
    bytes: Vec<u8>,
) -> Result<(), SecretStoreError> {
    let killed_here = match &stored.app {
        App::Doomed { name: doomed, kill } if *doomed == name => Some(*kill),
        _ => None,
    };
    if killed_here != Some(Kill::Before) {
        stored.device.insert(name, bytes);
    }
    if killed_here.is_some() {
        stored.app = App::Killed;
        return Err(killed());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: the phone counts as locked until the test says it has no
    // screen lock.
    #[test]
    fn the_screen_lock_answers_what_was_set() {
        let store = InMemorySecretStore::default();
        assert_eq!(store.is_device_secure(), Ok(true));
        store.answer_device_secure(false);
        assert_eq!(store.is_device_secure(), Ok(false));
    }

    // Scenario: a secret kept on this phone alone is put, read, replaced
    // and deleted. A name that is no file's is refused.
    #[test]
    fn a_device_secret_is_put_read_replaced_and_deleted() {
        let store = InMemorySecretStore::default();
        let marker = || "marker".to_string();
        assert_eq!(store.device_secret_get(marker()), Ok(None));
        assert_eq!(store.device_secret_put(marker(), vec![1]), Ok(()));
        assert_eq!(store.device_secret_put(marker(), vec![2]), Ok(()));
        assert_eq!(store.device_secret_get(marker()), Ok(Some(vec![2])));
        assert_eq!(store.device_secret_delete(marker()), Ok(()));
        assert_eq!(store.device_secret_get(marker()), Ok(None));
        assert_eq!(store.device_secret_delete(marker()), Ok(()));

        let bad = || "../marker".to_string();
        let put = store.device_secret_put(bad(), vec![1]);
        assert!(
            matches!(put, Err(SecretStoreError::Store { .. })),
            "{put:?}"
        );
        let read = store.device_secret_get(bad());
        assert!(
            matches!(read, Err(SecretStoreError::Read { .. })),
            "{read:?}"
        );
        let deleted = store.device_secret_delete(bad());
        assert!(matches!(deleted, Err(SecretStoreError::Delete { .. })));
    }

    // Scenario: the phone is not unlocked since it started. A secret kept on
    // it alone is told locked – never absent –, and nothing is put or
    // deleted; unlocked, it is the one before.
    #[test]
    fn a_device_secret_is_locked_until_the_first_unlock() {
        let store = InMemorySecretStore::default();
        let marker = || "marker".to_string();
        store.device_secret_put(marker(), vec![1]).expect("put");
        store.set_locked(true);
        fn locked<T>(name: &str) -> Result<T, SecretStoreError> {
            Err(SecretStoreError::Locked {
                name: name.to_string(),
                reason: "the phone is not unlocked since it started".to_string(),
            })
        }
        assert_eq!(store.device_secret_get(marker()), locked("marker"));
        assert_eq!(store.device_secret_get("none".to_string()), locked("none"));
        assert_eq!(store.device_secret_put(marker(), vec![2]), locked("marker"));
        assert_eq!(store.device_secret_delete(marker()), locked("marker"));
        store.set_locked(false);
        assert_eq!(store.device_secret_get(marker()), Ok(Some(vec![1])));
    }

    // Scenario: a put replaces in one step. The app is killed in a put of a
    // secret kept on this phone: before it took effect the old one stands,
    // whole, after it the new one. Another secret's put is not the one. From
    // the kill on nothing is answered, until the app is started again; the
    // put made anew takes effect, the plan is spent.
    #[test]
    fn a_device_secret_put_killed_leaves_the_old_one_or_the_new() {
        for (kill, stands) in [(Kill::Before, vec![1]), (Kill::After, vec![2, 2])] {
            let store = InMemorySecretStore::default();
            let put = |bytes| store.device_secret_put("marker".to_string(), bytes);
            put(vec![1]).expect("put");
            store.kill_in_next_put("marker", kill);
            assert_eq!(
                store.device_secret_put("other".to_string(), vec![7]),
                Ok(()),
                "another secret's put is not the one"
            );
            assert!(put(vec![2, 2]).is_err());
            assert!(store.device_secret_get("marker".to_string()).is_err());
            assert!(put(vec![3]).is_err());
            assert!(store.device_secret_delete("marker".to_string()).is_err());
            assert!(store.require_user_presence("export".to_string()).is_err());
            assert!(store.is_device_secure().is_err());

            store.start_again();
            let read = store.device_secret_get("marker".to_string());
            assert_eq!(read, Ok(Some(stands)));
            put(vec![2, 2]).expect("made anew");
            let read = store.device_secret_get("marker".to_string());
            assert_eq!(read, Ok(Some(vec![2, 2])));
        }
    }

    // Scenario: presence is confirmed until the test says the user
    // declined.
    #[test]
    fn presence_answers_what_was_set() {
        let store = InMemorySecretStore::default();
        assert_eq!(store.require_user_presence("export".to_string()), Ok(true));
        store.answer_presence(false);
        assert_eq!(store.require_user_presence("export".to_string()), Ok(false));
    }
}
