//! Which of a key store's keys go when the throwaway keys are deleted by
//! their name: one choice for every key store – the chip's, the software's,
//! a mock's.

use crate::{DeletedKeys, EphemeralKeyPrefix, MOST_KEYS_DELETED};

/// Deletes, of the keys `tags` names, those that begin with `prefix` and are
/// not among `except`: [`MOST_KEYS_DELETED`] at most, by their names' order.
/// One that `delete` refuses keeps no other: the first refusal is the error
/// once the rest was tried.
pub fn delete_ephemeral_of<E>(
    prefix: EphemeralKeyPrefix,
    except: &[String],
    tags: Vec<String>,
    mut delete: impl FnMut(&str) -> Result<(), E>,
) -> Result<DeletedKeys, E> {
    delete_ephemeral_at_once(prefix, except, tags, |doomed| {
        let refusals: Vec<E> = doomed.iter().filter_map(|tag| delete(tag).err()).collect();
        refusals.into_iter().next().map_or(Ok(()), Err)
    })
}

/// [`delete_ephemeral_of`] where one call of `delete` deletes them all.
pub(crate) fn delete_ephemeral_at_once<E>(
    prefix: EphemeralKeyPrefix,
    except: &[String],
    tags: Vec<String>,
    delete: impl FnOnce(&[String]) -> Result<(), E>,
) -> Result<DeletedKeys, E> {
    let mut doomed: Vec<String> = tags
        .into_iter()
        .filter(|tag| prefix.begins(tag) && !except.contains(tag))
        .collect();
    doomed.sort_unstable();
    doomed.dedup();
    let left = doomed.len().saturating_sub(MOST_KEYS_DELETED);
    doomed.truncate(MOST_KEYS_DELETED);
    delete(&doomed)?;
    Ok(DeletedKeys {
        deleted: count(doomed.len()),
        left: count(left),
    })
}

fn count(keys: usize) -> u32 {
    u32::try_from(keys).unwrap_or(u32::MAX)
}

/// The tags a platform lists, each ended by a zero byte.
#[cfg(any(test, target_os = "ios", target_os = "android"))]
pub(crate) fn tags_of(listed: &[u8]) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(listed)
        .map_err(|error| format!("the listed tags are no UTF-8: {error}"))?;
    Ok(text.split_terminator('\0').map(str::to_string).collect())
}

/// The list a platform reads of `tags`, each ended by a zero byte; none of
/// them holds one ([`tags_of`] made them).
#[cfg(any(test, target_os = "android"))]
pub(crate) fn listed(tags: &[String]) -> Vec<u8> {
    tags.iter().flat_map(|tag| tag.bytes().chain([0])).collect()
}

/// What Android answers of the keys it was to delete: those it refused, and
/// why.
#[cfg(any(test, target_os = "android"))]
pub(crate) fn refusals_of(answer: &[u8]) -> Result<Vec<(String, String)>, String> {
    let mut words = tags_of(answer)?.into_iter();
    let mut refusals = Vec::new();
    while let Some(tag) = words.next() {
        let why = words
            .next()
            .ok_or_else(|| format!("no reason is told why '{tag}' was refused"))?;
        refusals.push((tag, why));
    }
    Ok(refusals)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON_AIR: EphemeralKeyPrefix = match EphemeralKeyPrefix::try_new("app.ephemeral.") {
        Ok(prefix) => prefix,
        Err(_) => panic!("a prefix"),
    };

    fn names(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|tag| tag.to_string()).collect()
    }

    /// What is deleted of `tags`, and the answer.
    fn deleted_of(tags: Vec<String>, except: &[&str]) -> (Vec<String>, DeletedKeys) {
        let mut gone = Vec::new();
        let answer = delete_ephemeral_of(ON_AIR, &names(except), tags, |tag| {
            gone.push(tag.to_string());
            Ok::<(), String>(())
        });
        (gone, answer.expect("none is refused"))
    }

    // Scenario: a store holds the keys of earlier runs, the one in use, the
    // device's key and others': those of earlier runs go, each once, however
    // often it is listed – nothing that only looks like them.
    #[test]
    fn the_keys_that_begin_so_go_but_the_named_ones() {
        let tags = names(&[
            "app.ephemeral.b",
            "leaf_1",
            "app.ephemeral.now",
            "app.ephemeral.a",
            "app.ephemeral.a",
            "app.ephemeral.",
            "app.ephemeral",
            "app.device.1",
            "other.app.ephemeral.a",
            "APP.ephemeral.a",
            "",
        ]);
        let (gone, answer) = deleted_of(tags.clone(), &["app.ephemeral.now", "leaf_1"]);
        assert_eq!(
            gone,
            names(&["app.ephemeral.", "app.ephemeral.a", "app.ephemeral.b"])
        );
        assert_eq!(
            answer,
            DeletedKeys {
                deleted: 3,
                left: 0
            }
        );

        let (gone, answer) = deleted_of(names(&["leaf_1"]), &[]);
        assert_eq!(gone, names(&[]));
        assert_eq!(answer, DeletedKeys::default());
    }

    // Scenario: a year of app starts. A call deletes 32, by their names'
    // order, and says how many it left; so does the next, until none is.
    #[test]
    fn a_call_deletes_so_many_and_says_what_it_left() {
        let mut tags: Vec<String> = (0..70).map(|n| format!("app.ephemeral.{n:03}")).collect();
        for (deleted, left) in [(32, 37), (32, 5), (5, 0), (0, 0)] {
            let (gone, answer) = deleted_of(tags.clone(), &["app.ephemeral.069"]);
            assert_eq!(answer, DeletedKeys { deleted, left });
            tags.retain(|tag| !gone.contains(tag));
        }
        assert_eq!(tags, names(&["app.ephemeral.069"]));
    }

    // Scenario: the store refuses one: the others go all the same, and the
    // first refusal is the error.
    #[test]
    fn a_refused_key_keeps_no_other() {
        let tags = names(&["app.ephemeral.a", "app.ephemeral.b", "app.ephemeral.c"]);
        let mut gone = Vec::new();
        let answer = delete_ephemeral_of(ON_AIR, &[], tags, |tag| match tag {
            "app.ephemeral.c" => {
                gone.push(tag.to_string());
                Ok(())
            }
            refused => Err(refused.to_string()),
        });
        assert_eq!(answer, Err("app.ephemeral.a".to_string()));
        assert_eq!(gone, names(&["app.ephemeral.c"]));
    }

    // Scenario: a platform deletes the chosen ones in one call, and is not
    // asked for more; what it refuses is the error.
    #[test]
    fn many_are_deleted_by_one_call() {
        let tags: Vec<String> = (0..40).map(|n| format!("app.ephemeral.{n:03}")).collect();
        let mut calls = Vec::new();
        let answer = delete_ephemeral_at_once(ON_AIR, &tags[..1], tags.clone(), |doomed| {
            calls.push(doomed.to_vec());
            Ok::<(), String>(())
        });
        assert_eq!(
            answer,
            Ok(DeletedKeys {
                deleted: 32,
                left: 7
            })
        );
        assert_eq!(calls, [tags[1..33].to_vec()]);
        let refused = delete_ephemeral_at_once(ON_AIR, &[], tags, |_| Err("refused"));
        assert_eq!(refused, Err("refused"));
    }

    // Scenario: what Android answers of the keys it was to delete, as
    // `KeyTags.kt` writes it, and the list it is handed.
    #[test]
    fn refusals_are_read_with_their_tags() {
        assert_eq!(refusals_of(b""), Ok(vec![]));
        let why = "java.io.IOException: why";
        let refusals = ["\u{fc}", "b"].map(|tag| (tag.to_string(), why.to_string()));
        assert_eq!(
            refusals_of(format!("\u{fc}\0{why}\0b\0{why}\0").as_bytes()),
            Ok(refusals.to_vec())
        );
        assert!(refusals_of(b"\xFF\0why\0").is_err());
        assert!(refusals_of(b"a\0why\0b\0").is_err());
        let tags = names(&["a.b", "\u{fc}"]);
        assert_eq!(listed(&tags), "a.b\0\u{fc}\0".as_bytes());
        assert_eq!(tags_of(&listed(&tags)), Ok(tags));
        assert_eq!(listed(&[]), b"");
    }

    // Scenario: what a platform lists: no tag, one, two, one without a
    // text; what is no UTF-8 is refused, never guessed at.
    #[test]
    fn the_listed_tags_end_with_a_zero_byte() {
        assert_eq!(tags_of(b""), Ok(names(&[])));
        assert_eq!(tags_of(b"a\0"), Ok(names(&["a"])));
        assert_eq!(
            tags_of("a.b\0\u{fc}\0".as_bytes()),
            Ok(names(&["a.b", "\u{fc}"]))
        );
        assert_eq!(tags_of(b"\0a\0"), Ok(names(&["", "a"])));
        assert!(tags_of(b"\xFF\0").is_err());
    }
}
