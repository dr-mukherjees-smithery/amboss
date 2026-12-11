//! The two names a tag's key stands under. A key is replaced by making the
//! new one under the name that is free and deleting the old one after that –
//! no key store renames a key, and one made over another is, on Android,
//! none at all where the making fails. Where both names hold one, the tag's
//! own counts: cut short at any step, what is read is the old key or the new
//! one, and what is left over is read by nobody.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::ephemeral_keys::delete_ephemeral_at_once;
use crate::stored_names::{second_key, tag_of_key};
use crate::{DeletedKeys, EphemeralKeyPrefix, SecureHardwareError};

/// The typed failure Swift and Kotlin tell a locked key store by: the
/// capability's first.
pub(crate) const LOCKED: i64 = 0;

/// What a platform's key store answers when it does not answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum StoreError {
    /// It cannot be read now – the phone is not unlocked since it started –,
    /// so whether a key stands cannot be told
    /// ([`SecureHardwareError::Locked`]).
    #[error("{0}")]
    Locked(String),
    /// It refused, or failed.
    #[error("{0}")]
    Failed(String),
}

impl StoreError {
    /// The platform's typed failure `code`.
    pub(crate) fn typed(code: i64, message: String) -> Self {
        match code {
            LOCKED => Self::Locked(message),
            _ => Self::Failed(message),
        }
    }

    /// The contract's error of a call about `tag`: a locked store's is
    /// [`SecureHardwareError::Locked`], any other's what `failed` makes of
    /// the reason.
    pub(crate) fn about(
        self,
        tag: &str,
        failed: impl FnOnce(String) -> SecureHardwareError,
    ) -> SecureHardwareError {
        match self {
            Self::Locked(reason) => SecureHardwareError::Locked {
                tag: tag.to_string(),
                reason,
            },
            Self::Failed(reason) => failed(reason),
        }
    }
}

/// What a platform does with keys by their single names. What it answers is
/// sure: a key it cannot tell of is an error, not one that is not there.
pub(crate) trait NamedKeys {
    /// Whether a key stands under `name`.
    fn stands(&self, name: &str) -> Result<bool, StoreError>;

    /// Makes a key under `name`, refused where one stands.
    fn make(&self, name: &str) -> Result<(), StoreError>;

    /// Deletes the keys under `names` – none there counts as deleted –; the
    /// refused ones and why. A refused one keeps no other.
    fn delete(&self, names: &[String]) -> Vec<(String, StoreError)>;

    /// The names that begin with `prefix`.
    fn names(&self, prefix: EphemeralKeyPrefix) -> Result<Vec<String>, StoreError>;
}

/// Makes a new key for `tag`, in place of one it has. Nothing is deleted
/// before the new one stands; an error leaves the old one or the new one.
pub(crate) fn replace(keys: &impl NamedKeys, tag: &str) -> Result<(), StoreError> {
    let _one = one_at_a_time();
    let second = second_key(tag);
    match (keys.stands(tag)?, keys.stands(&second)?) {
        (false, false) => keys.make(tag),
        (false, true) => {
            // Read from now on; the old one is not any more.
            keys.make(tag)?;
            gone(keys.delete(&[second]))
        }
        (true, left_over) => {
            if left_over {
                gone(keys.delete(std::slice::from_ref(&second)))?;
            }
            keys.make(&second)?;
            // Read once the old one is gone.
            gone(keys.delete(&[tag.to_string()]))
        }
    }
}

/// Deletes the key of `tag`, the name that is not read first: cut short, what
/// is read is what was read before, or there is none.
pub(crate) fn delete(
    tag: &str,
    mut delete: impl FnMut(&str) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let _one = one_at_a_time();
    delete(&second_key(tag))?;
    delete(tag)
}

/// What `ask` finds under the name that counts of `tag`'s.
pub(crate) fn in_use<T>(
    tag: &str,
    mut ask: impl FnMut(&str) -> Result<Option<T>, StoreError>,
) -> Result<Option<T>, StoreError> {
    if let Some(found) = ask(tag)? {
        return Ok(Some(found));
    }
    // It is not there, or was not yet: while both names are asked nothing
    // is replaced.
    let _one = one_at_a_time();
    match ask(tag)? {
        Some(found) => Ok(Some(found)),
        None => ask(&second_key(tag)),
    }
}

/// Deletes the throwaway keys ([`delete_ephemeral_at_once`]), each by both
/// names, the one that is not read first.
pub(crate) fn delete_ephemeral(
    keys: &impl NamedKeys,
    prefix: EphemeralKeyPrefix,
    except: &[String],
) -> Result<DeletedKeys, SecureHardwareError> {
    let _one = one_at_a_time();
    let names = keys
        .names(prefix)
        .map_err(|why| why.about(&prefix.to_string(), SecureHardwareError::ApiCall))?;
    let tags = names.iter().map(|name| tag_of_key(name).to_string());
    delete_ephemeral_at_once(prefix, except, tags.collect(), |doomed| {
        let seconds: Vec<String> = doomed
            .iter()
            .map(|tag| second_key(tag))
            .filter(|second| names.contains(second))
            .collect();
        let stay = keys.delete(&seconds);
        let hides_one = |tag: &String| stay.iter().any(|(name, _)| tag_of_key(name) == tag);
        let firsts: Vec<String> = doomed
            .iter()
            .filter(|tag| names.contains(tag) && !hides_one(tag))
            .cloned()
            .collect();
        let refused = keys.delete(&firsts);
        match stay.into_iter().chain(refused).next() {
            None => Ok(()),
            Some((name, why)) => {
                let tag = tag_of_key(&name);
                Err(why.about(tag, |reason| SecureHardwareError::KeyDeletion {
                    tag: tag.to_string(),
                    reason,
                }))
            }
        }
    })
}

fn gone(refused: Vec<(String, StoreError)>) -> Result<(), StoreError> {
    refused
        .into_iter()
        .next()
        .map_or(Ok(()), |(_, why)| Err(why))
}

/// Whoever makes and deletes keys does so alone, in whichever value of the
/// capability: what a name holds in between is nobody's to read.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    const TAG: &str = "leaf_1";
    const ON_AIR: EphemeralKeyPrefix = match EphemeralKeyPrefix::try_new("app.ephemeral.") {
        Ok(prefix) => prefix,
        Err(_) => panic!("a prefix"),
    };

    /// What becomes of one step of a call.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Cut {
        KilledBefore,
        KilledAfter,
        Refused,
        /// Done, but answered as refused.
        Unanswered,
    }
    use Cut::*;
    const CUTS: [Cut; 4] = [KilledBefore, KilledAfter, Refused, Unanswered];

    /// A platform's keys – each the number it was made as –, whose calls can
    /// be cut short at one step.
    #[derive(Default)]
    struct Keys {
        stand: Mutex<BTreeMap<String, u32>>,
        made: AtomicU32,
        steps: Mutex<Vec<String>>,
        cut: Option<(usize, Cut)>,
        refuse: Vec<String>,
        killed: AtomicBool,
        /// The phone not unlocked since it started: every step is refused
        /// as locked, and nothing done.
        locked: bool,
    }

    impl Keys {
        fn of(names: &[&str]) -> Self {
            let names = names.iter().map(|name| name.to_string());
            Self {
                stand: Mutex::new(names.zip(1..).collect()),
                made: AtomicU32::new(100),
                ..Self::default()
            }
        }

        /// The same keys, the app started again.
        fn started_again(self, cut: Option<(usize, Cut)>) -> Self {
            Self {
                stand: self.stand,
                made: self.made,
                cut,
                ..Self::default()
            }
        }

        fn step<T>(&self, what: &str, done: impl FnOnce() -> T) -> Result<T, StoreError> {
            if self.locked {
                return Err(StoreError::Locked("locked".to_string()));
            }
            if self.killed.load(SeqCst) {
                return Err(failed("killed"));
            }
            let number = self.steps().len();
            self.steps.lock().expect("the steps").push(what.to_string());
            match self.cut.filter(|(at, _)| *at == number) {
                None => Ok(done()),
                Some((_, KilledBefore)) => {
                    self.killed.store(true, SeqCst);
                    Err(failed("killed"))
                }
                Some((_, KilledAfter)) => {
                    done();
                    self.killed.store(true, SeqCst);
                    Err(failed("killed"))
                }
                Some((_, Refused)) => Err(failed("refused")),
                Some((_, Unanswered)) => {
                    done();
                    Err(failed("refused"))
                }
            }
        }

        fn under(&self, name: &str) -> Option<u32> {
            self.stand.lock().expect("the keys").get(name).copied()
        }

        /// The key that is read.
        fn read(&self, tag: &str) -> Option<u32> {
            in_use(tag, |name| Ok(self.under(name))).expect("reads")
        }

        fn stand(&self) -> Vec<String> {
            let stand = self.stand.lock().expect("the keys");
            stand.keys().cloned().collect()
        }

        fn steps(&self) -> Vec<String> {
            self.steps.lock().expect("the steps").clone()
        }

        fn made(&self) -> u32 {
            self.made.load(SeqCst)
        }
    }

    fn failed(why: &str) -> StoreError {
        StoreError::Failed(why.to_string())
    }

    impl NamedKeys for Keys {
        fn stands(&self, name: &str) -> Result<bool, StoreError> {
            self.step(&format!("stands {name}"), || self.under(name).is_some())
        }

        fn make(&self, name: &str) -> Result<(), StoreError> {
            assert_eq!(self.under(name), None, "made over another");
            self.step(&format!("make {name}"), || {
                let number = self.made.fetch_add(1, SeqCst) + 1;
                let mut stand = self.stand.lock().expect("the keys");
                stand.insert(name.to_string(), number);
            })
        }

        fn delete(&self, names: &[String]) -> Vec<(String, StoreError)> {
            let mut refused = Vec::new();
            for name in names {
                let deleted = match self.refuse.contains(name) {
                    true => Err(failed("refused")),
                    false => self.step(&format!("delete {name}"), || {
                        self.stand.lock().expect("the keys").remove(name);
                    }),
                };
                if let Err(why) = deleted {
                    refused.push((name.clone(), why));
                }
            }
            refused
        }

        fn names(&self, prefix: EphemeralKeyPrefix) -> Result<Vec<String>, StoreError> {
            self.step("names", || {
                let names = self.stand().into_iter();
                names.filter(|name| prefix.begins(name)).collect()
            })
        }
    }

    fn second() -> String {
        second_key(TAG)
    }

    /// What a tag's names can hold when a call begins.
    fn starts() -> [Vec<String>; 4] {
        [
            vec![],
            vec![TAG.to_string()],
            vec![second()],
            vec![TAG.to_string(), second()],
        ]
    }

    fn keys_of(names: &[String]) -> Keys {
        Keys::of(&names.iter().map(String::as_str).collect::<Vec<_>>())
    }

    // Scenario: the first key of a tag stands under the tag, as it always
    // did; nothing is deleted for it.
    #[test]
    fn a_first_key_stands_under_its_tag() {
        let keys = Keys::default();
        assert_eq!(replace(&keys, TAG), Ok(()));
        assert_eq!(keys.stand(), [TAG]);
        let asked = format!("stands {}", second());
        assert_eq!(keys.steps(), ["stands leaf_1", &asked, "make leaf_1"]);
    }

    // Scenario: a key is replaced, again and again: the new one is read,
    // none stands beside it, and it was made before the old one went.
    #[test]
    fn a_key_is_replaced_by_the_new_one_alone() {
        let mut keys = Keys::of(&[TAG]);
        for number in 101..105 {
            assert_eq!(replace(&keys, TAG), Ok(()));
            assert_eq!(keys.read(TAG), Some(number));
            assert_eq!(keys.stand().len(), 1);
            let steps = keys.steps();
            let at = |what: &str| steps.iter().position(|step| step.starts_with(what));
            assert!(at("make") < at("delete"), "{steps:?}");
            keys = keys.started_again(None);
        }
    }

    // Scenario: a key is replaced, and the call killed, refused or not
    // answered at every one of its steps, from everything an earlier one can
    // have left. What is read is the old key or the new one, the old one
    // where nothing was done yet; an answer means the new one alone. The
    // next one goes through, and a deletion leaves none.
    #[test]
    fn a_replacing_cut_short_leaves_the_old_key_or_the_new_one() {
        let mut cases = 0;
        for start in starts() {
            for cut in CUTS {
                for at in 0..8 {
                    let keys = keys_of(&start).started_again(Some((at, cut)));
                    let old = keys.read(TAG);
                    let answer = replace(&keys, TAG);
                    cases += usize::from(keys.steps().len() > at);
                    let what = format!("{start:?} {cut:?} {at}: {:?}", keys.steps());
                    let (read, made) = (keys.read(TAG), keys.made());
                    let new = (made > 100).then_some(made);
                    assert!(read == old || (read == new && new.is_some()), "{what}");
                    match answer {
                        Ok(()) => {
                            assert!(read == new && keys.stand().len() == 1, "{what}");
                        }
                        Err(_) => assert!(keys.steps().len() > at, "{what}"),
                    }

                    let keys = keys.started_again(None);
                    assert_eq!(replace(&keys, TAG), Ok(()), "{what}");
                    assert_eq!(keys.read(TAG), Some(made + 1), "{what}");
                    assert_eq!(keys.stand().len(), 1, "{what}");
                    assert_eq!(
                        delete(TAG, |name| gone(keys.delete(&[name.into()]))),
                        Ok(())
                    );
                    assert_eq!(keys.stand(), [""; 0], "{what}");
                }
            }
        }
        // Three, four, four and five steps, cut short in four ways.
        assert_eq!(cases, 4 * (3 + 4 + 4 + 5));
    }

    // Scenario: no key can be deleted. Nothing is lost: the old one is read,
    // or the new one.
    #[test]
    fn what_cannot_be_deleted_costs_no_key() {
        for start in starts() {
            let keys = Keys {
                refuse: vec![TAG.to_string(), second()],
                ..keys_of(&start)
            };
            let old = keys.read(TAG);
            for _ in 0..3 {
                let answer = replace(&keys, TAG);
                assert_eq!(answer.is_ok(), old.is_none() && keys.made() == 101);
                let read = keys.read(TAG);
                assert!(
                    read.is_some() && (read == old || read == Some(101)),
                    "{start:?}"
                );
            }
        }
    }

    // Scenario: a deletion cut short at every step: what is read is what was
    // read before, or there is none; never what was left over. The next one
    // leaves none.
    #[test]
    fn a_deletion_cut_short_brings_nothing_back() {
        for start in starts() {
            for cut in CUTS {
                for at in 0..3 {
                    let keys = keys_of(&start).started_again(Some((at, cut)));
                    let old = keys.read(TAG);
                    let answer = delete(TAG, |name| gone(keys.delete(&[name.into()])));
                    let what = format!("{start:?} {cut:?} {at}");
                    let read = keys.read(TAG);
                    assert!(read.is_none() || read == old, "{what}");
                    assert!(answer.is_err() || keys.stand().is_empty(), "{what}");
                    let keys = keys.started_again(None);
                    assert_eq!(
                        delete(TAG, |name| gone(keys.delete(&[name.into()]))),
                        Ok(())
                    );
                    assert_eq!(keys.stand(), [""; 0], "{what}");
                }
            }
        }
    }

    // Scenario: what is asked of a tag: the key under the tag, then – only
    // where there is none – the one under its second name. An error is none
    // of both: it is told.
    #[test]
    fn the_tags_own_key_counts() {
        for (start, read) in starts().iter().zip([None, Some(1), Some(1), Some(1)]) {
            assert_eq!(keys_of(start).read(TAG), read, "{start:?}");
        }
        let mut asked = Vec::new();
        let found = in_use(TAG, |name| {
            asked.push(name.to_string());
            Ok(Some(()))
        });
        assert_eq!((found, asked), (Ok(Some(())), vec![TAG.to_string()]));

        let refused = |fails: &str| {
            in_use(TAG, |name| match name == fails {
                true => Err::<Option<()>, _>(failed("refused")),
                false => Ok(None),
            })
        };
        assert_eq!(refused(TAG), Err(failed("refused")));
        assert_eq!(refused(&second()), Err(failed("refused")));
    }

    // Scenario: the phone is not unlocked since it started, so its key store
    // tells nothing but that. Whatever a tag's names hold: a key is not made,
    // not deleted and not told missing – "locked", never "none". Unlocked, the
    // key read is the one read before.
    #[test]
    fn a_locked_store_changes_nothing_and_tells_no_key_missing() {
        fn locked<T>() -> Result<T, StoreError> {
            Err(StoreError::Locked("locked".to_string()))
        }
        for start in starts() {
            let keys = Keys {
                locked: true,
                ..keys_of(&start)
            };
            let what = format!("{start:?}");
            assert_eq!(replace(&keys, TAG), locked(), "{what}");
            let read = in_use(TAG, |name| keys.step("ask", || keys.under(name)));
            assert_eq!(read, locked(), "{what}");
            let deleted = delete(TAG, |name| gone(keys.delete(&[name.into()])));
            assert_eq!(deleted, locked(), "{what}");
            assert_eq!(
                delete_ephemeral(&keys, ON_AIR, &in_use_now()),
                Err(SecureHardwareError::Locked {
                    tag: ON_AIR.to_string(),
                    reason: "locked".to_string()
                }),
                "{what}"
            );
            assert_eq!(keys.stand(), keys_of(&start).stand(), "{what}");
            assert_eq!((keys.steps(), keys.made()), (vec![], 100), "{what}");
            let unlocked = keys.started_again(None);
            assert_eq!(unlocked.read(TAG), keys_of(&start).read(TAG), "{what}");
        }
    }

    // Scenario: a throwaway key whose deletion the store refuses as locked:
    // the error says locked, with the key's tag.
    #[test]
    fn a_throwaway_key_refused_as_locked_tells_it() {
        struct LockedAt(Keys, String);
        impl NamedKeys for LockedAt {
            fn stands(&self, name: &str) -> Result<bool, StoreError> {
                self.0.stands(name)
            }
            fn make(&self, name: &str) -> Result<(), StoreError> {
                self.0.make(name)
            }
            fn delete(&self, names: &[String]) -> Vec<(String, StoreError)> {
                let (locked, others) = names.iter().cloned().partition(|name| *name == self.1);
                let locked: Vec<String> = locked;
                let refused = locked
                    .into_iter()
                    .map(|name| (name, StoreError::Locked("locked".to_string())));
                refused.chain(self.0.delete(&others)).collect()
            }
            fn names(&self, prefix: EphemeralKeyPrefix) -> Result<Vec<String>, StoreError> {
                self.0.names(prefix)
            }
        }
        let keys = LockedAt(keys_of(&throwaway()), second_key("app.ephemeral.b"));
        assert_eq!(
            delete_ephemeral(&keys, ON_AIR, &in_use_now()),
            Err(SecureHardwareError::Locked {
                tag: "app.ephemeral.b".to_string(),
                reason: "locked".to_string()
            })
        );
    }

    // Scenario: Swift and Kotlin tell a locked store by the typed failure
    // `LOCKED`; any other is a failure. The contract's error of a locked one
    // names the tag, whatever the call; of any other, it is the call's own.
    #[test]
    fn a_locked_store_is_an_error_of_its_own() {
        let locked = StoreError::Locked("m".to_string());
        assert_eq!(StoreError::typed(LOCKED, "m".to_string()), locked);
        for other in [1, 6, -1, 16] {
            assert_eq!(StoreError::typed(other, "m".to_string()), failed("m"));
        }
        let generation = SecureHardwareError::KeyGeneration;
        assert_eq!(
            locked.about(TAG, generation),
            SecureHardwareError::Locked {
                tag: TAG.to_string(),
                reason: "m".to_string()
            }
        );
        assert_eq!(
            failed("m").about(TAG, generation),
            SecureHardwareError::KeyGeneration("m".to_string())
        );
    }

    // Scenario: a key that stands under its second name is replaced while it
    // is asked for, between the two names: it is found all the same.
    #[test]
    fn a_key_is_found_while_it_is_replaced() {
        /// Whether it is replaced, on another thread, within `wait`.
        fn replaced(keys: &Arc<Keys>, wait: Duration) -> bool {
            let (keys, (done, is_done)) = (keys.clone(), mpsc::channel());
            std::thread::spawn(move || done.send(replace(&*keys, TAG)));
            is_done.recv_timeout(wait) == Ok(Ok(()))
        }

        // Before the two names are asked together.
        let (keys, mut asked) = (Arc::new(keys_of(&[second()])), 0);
        let found = in_use(TAG, |name| {
            let found = keys.under(name);
            asked += 1;
            assert!(asked != 1 || replaced(&keys, Duration::from_secs(5)));
            Ok(found)
        });
        assert_eq!(found, Ok(Some(101)));

        // While they are: it waits for its turn.
        let (keys, mut asked) = (Arc::new(keys_of(&[second()])), 0);
        let found = in_use(TAG, |name| {
            let found = keys.under(name);
            asked += 1;
            assert!(asked != 2 || !replaced(&keys, Duration::from_millis(100)));
            Ok(found)
        });
        assert_eq!(found, Ok(Some(1)));
    }

    /// The names of throwaway keys: never replaced, replaced, cut short in
    /// between, the one in use and one that only looks like them.
    fn throwaway() -> Vec<String> {
        vec![
            "app.ephemeral.a".to_string(),
            second_key("app.ephemeral.b"),
            "app.ephemeral.c".to_string(),
            second_key("app.ephemeral.c"),
            "app.ephemeral.now".to_string(),
            second_key("app.ephemeral.now"),
            second_key("app.ephemeral"),
        ]
    }

    fn in_use_now() -> Vec<String> {
        vec!["app.ephemeral.now".to_string()]
    }

    // Scenario: the throwaway keys go by both their names; the one in use
    // stays with what a kill left beside it, and so does a key whose second
    // name alone begins so. A key counts once.
    #[test]
    fn throwaway_keys_go_by_both_names() {
        let keys = keys_of(&throwaway());
        assert_eq!(
            delete_ephemeral(&keys, ON_AIR, &in_use_now()),
            Ok(DeletedKeys {
                deleted: 3,
                left: 0
            })
        );
        let mut stays = throwaway().split_off(4);
        stays.sort();
        assert_eq!(keys.stand(), stays);
        let deletions = keys.steps().len() - 1;
        assert_eq!(deletions, 4, "each name once, none that is not there");
    }

    // Scenario: their deletion is killed or refused at every step. A key
    // that is read is the one read before – never what a kill had left
    // beside it –, and the next call deletes the rest.
    #[test]
    fn throwaway_keys_cut_short_bring_nothing_back() {
        let tags = ["app.ephemeral.a", "app.ephemeral.b", "app.ephemeral.c"];
        for cut in CUTS {
            for at in 0..6 {
                let keys = keys_of(&throwaway()).started_again(Some((at, cut)));
                let old = tags.map(|tag| keys.read(tag));
                let answer = delete_ephemeral(&keys, ON_AIR, &in_use_now());
                for (tag, old) in tags.into_iter().zip(old) {
                    let read = keys.read(tag);
                    assert!(read.is_none() || read == old, "{tag} {cut:?} {at}");
                }
                assert_eq!(answer.is_err(), at < 5, "{cut:?} {at}");
                let keys = keys.started_again(None);
                assert!(delete_ephemeral(&keys, ON_AIR, &in_use_now()).is_ok());
                assert_eq!(keys.stand().len(), 3, "{cut:?} {at}");
            }
        }
    }

    // Scenario: the store refuses a key: the error names its tag, the others
    // go. One whose left-over key stays, stays: that one would be read.
    #[test]
    fn a_refused_throwaway_key_keeps_no_other() {
        for (refused, tag, stays) in [
            ("app.ephemeral.a".to_string(), "app.ephemeral.a", 1),
            (second_key("app.ephemeral.b"), "app.ephemeral.b", 1),
            ("app.ephemeral.c".to_string(), "app.ephemeral.c", 1),
            (second_key("app.ephemeral.c"), "app.ephemeral.c", 2),
        ] {
            let keys = Keys {
                refuse: vec![refused.clone()],
                ..keys_of(&throwaway())
            };
            let before = keys.read(tag);
            assert_eq!(
                delete_ephemeral(&keys, ON_AIR, &in_use_now()),
                Err(SecureHardwareError::KeyDeletion {
                    tag: tag.to_string(),
                    reason: "refused".to_string()
                })
            );
            assert_eq!(keys.stand().len(), 3 + stays, "{refused}");
            assert_eq!(keys.read(tag), before, "{refused}");
        }
    }
}
