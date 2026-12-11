//! A key's fingerprint — the single derivation (the contracts crate holds
//! only the [`Fingerprint`] type). Two derivations that drift would show
//! different words on the two phones and verification becomes impossible.
//!
//! Per KEY, not per pair: the fingerprint v2 ([`fingerprint_digest_v2`]) is
//! Argon2id of the key at the app's [`FingerprintCost`], salted with
//! `<app id>:fp:v2`, cut to ten bytes; its five big-endian u16 slices index
//! [`DICTIONARY`]. 80 bits, so an attacker who wants a key with the same
//! words as a fixed target faces a second-preimage search of 2^80 Argon2id
//! runs, not hashes; a pair digest would have allowed a birthday search
//! when both keys are in the attacker's hands.
//!
//! Pure, no state, nothing read from the OS (feature `fingerprint`, no
//! `impl`): a core's shell function or view may call it. The tap pool's
//! randomness comes in – a seed ([`pool_for`]) or the random capability
//! ([`pool`]).
//!
//! What the pool's randomness is for: the unverified side taps the other's
//! five words in order out of the pool, fresh decoys and order per attempt.
//! The words are a public function of a public key, so the draw is no
//! secret – an attacker who swapped the key gains nothing from knowing it:
//! the pool holds the swapped key's words, not the ones the real peer reads
//! out. It bounds the user who taps blind (five in order out of twenty, one
//! in 1,860,480 per attempt) and keeps positions from being learnt: it must
//! be uniform and fresh, not secret. No key, nonce or secret is derived
//! from it. The random capability's implementation is a CSPRNG all the same.

use crate::label;
use crate::{
    FINGERPRINT_WORDS, Fingerprint, FingerprintCost, FingerprintCostError, FingerprintDigest,
    PublicKey,
};
use amboss_device_info::AppId;
use amboss_random::RandomEffects;
use argon2::{Algorithm, Argon2, Block, Params, Version};
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha12Rng;

/// Decoys sharing this many leading letters with a correct word are
/// near-misses — "book…" read aloud could be any of them.
pub const NEAR_MISS_PREFIX: usize = 3;
/// Decoys within this Levenshtein distance of a correct word are
/// near-misses — one misheard letter either way.
pub const NEAR_MISS_EDIT_DISTANCE: usize = 2;
/// The largest pool `pool_for` builds — bounds the rejection sampling.
pub const POOL_MAX: usize = 64;

/// The full 2^16 English dictionary — one word per line in
/// `sas_wordlist_en.txt`, sorted, line number (0-based) = the u16 index
/// a derivation extracts, so every u16 maps to exactly one word.
///
/// Provenance: niceware's 65,536-word SIL-English list (MIT,
/// <https://github.com/diracdeltas/niceware>), screened against the
/// LDNOOBW English profanity list (37 replacements, 2026-08-31), then
/// swept for typed entry (2026-09-04): the 49 one- and two-letter words
/// and one spelling of each of 251 homophone groups replaced by words from
/// the EFF long wordlist (CC-BY 3.0), re-sorted. English only for now.
pub static DICTIONARY: std::sync::LazyLock<Vec<&'static str>> =
    std::sync::LazyLock::new(|| include_str!("sas_wordlist_en.txt").lines().collect());

/// The ten-byte fingerprint v2 of `key`: Argon2id (v1.3) of it, SEC1
/// compressed, salted with `<app id>:fp:v2`, at `cost`. Slow by design – the
/// cost's memory is taken for the call –: never under a lock.
pub fn fingerprint_digest_v2(
    app_id: AppId,
    key: &PublicKey,
    cost: FingerprintCost,
) -> Result<FingerprintDigest, FingerprintCostError> {
    let refused = |error: argon2::Error| FingerprintCostError::Refused(error.to_string());
    let mut digest = [0u8; 10];
    let params = Params::new(
        cost.memory_kib(),
        cost.passes(),
        cost.lanes(),
        Some(digest.len()),
    )
    .map_err(refused)?;
    let mut memory = vec![Block::default(); params.block_count()];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            key.as_bytes(),
            &label(app_id, "fp:v2"),
            &mut digest,
            &mut memory,
        )
        .map_err(refused)?;
    Ok(FingerprintDigest(digest))
}

/// The five words of a digest.
pub fn words_of(digest: &FingerprintDigest) -> Fingerprint {
    Fingerprint::from_words(
        fingerprint_indices(digest)
            .map(|i| DICTIONARY.get(i).copied().unwrap_or_default().to_string()),
    )
}

/// The five dictionary indices of a digest: big-endian u16 pairs.
pub fn fingerprint_indices(digest: &FingerprintDigest) -> [usize; FINGERPRINT_WORDS] {
    let pairs = digest.0.as_chunks::<2>().0;
    std::array::from_fn(|i| {
        pairs
            .get(i)
            .map_or(0, |pair| usize::from(u16::from_be_bytes(*pair)))
    })
}

/// The dictionary word at `index` — every u16 has one (the dictionary is
/// the full 2^16 space, which a test holds).
pub fn word(index: u16) -> &'static str {
    DICTIONARY
        .get(usize::from(index))
        .copied()
        .unwrap_or_default()
}

/// Dictionary words starting with `prefix`, in dictionary order, at most
/// `limit` — the type-ahead source for typed verification.
pub fn suggest(prefix: &str, limit: usize) -> Vec<String> {
    let start = DICTIONARY.partition_point(|word| *word < prefix);
    DICTIONARY
        .get(start..)
        .unwrap_or_default()
        .iter()
        .take_while(|word| word.starts_with(prefix))
        .take(limit)
        .map(|word| word.to_string())
        .collect()
}

/// The u16 index of an exact dictionary word, `None` for anything else.
pub fn word_index(word: &str) -> Option<u16> {
    DICTIONARY.binary_search(&word).ok().map(|i| i as u16)
}

/// The tap pool for a fingerprint: its words plus `size - 5` decoys,
/// shuffled. Decoys are distinct dictionary words, never a correct word,
/// never a near-miss of one. A repeated fingerprint word appears twice —
/// the pool is a multiset and the UI selects chips by position. `size`
/// at or below the word count yields the words alone; above [`POOL_MAX`]
/// it is capped. Pure given `seed`: the decoys and the order are drawn
/// from ChaCha12 seeded with it – one seed, one pool.
pub fn pool_for(words: &Fingerprint, size: usize, seed: [u8; 32]) -> Vec<String> {
    let rng = &mut ChaCha12Rng::from_seed(seed);
    let wanted = size.min(POOL_MAX).saturating_sub(words.words.len());
    let mut decoys: Vec<&str> = Vec::with_capacity(wanted);
    // Rejection sampling over 65,536 candidates against five targets —
    // the workset grows until it holds `wanted` admissible words.
    while decoys.len() < wanted {
        let candidate = word(rng.random::<u16>());
        let admissible = !decoys.contains(&candidate)
            && !words
                .words
                .iter()
                .any(|word| word == candidate || is_near_miss(candidate, word));
        if admissible {
            decoys.push(candidate);
        }
    }
    let mut pool: Vec<String> = words
        .words
        .iter()
        .cloned()
        .chain(decoys.into_iter().map(str::to_string))
        .collect();
    pool.shuffle(rng);
    pool
}

/// [`pool_for`] over `words`, its seed drawn from `random` — a shell
/// function's entry: fresh decoys and order on every call.
pub fn pool(words: &Fingerprint, size: usize, random: &impl RandomEffects) -> Vec<String> {
    pool_for(words, size, random.seed())
}

fn is_near_miss(candidate: &str, word: &str) -> bool {
    let shared_prefix = candidate
        .bytes()
        .zip(word.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    shared_prefix >= NEAR_MISS_PREFIX || levenshtein(candidate, word) <= NEAR_MISS_EDIT_DISTANCE
}

/// Edit distance over bytes — the dictionary is lowercase ASCII.
fn levenshtein(a: &str, b: &str) -> usize {
    let b = b.as_bytes();
    let first_row: Vec<usize> = (0..=b.len()).collect();
    let last_row = a
        .as_bytes()
        .iter()
        .enumerate()
        .fold(first_row, |previous, (i, &byte_a)| {
            let mut current = Vec::with_capacity(b.len() + 1);
            current.push(i + 1);
            for ((&byte_b, &diagonal), &above) in
                b.iter().zip(&previous).zip(previous.iter().skip(1))
            {
                let left = current.last().copied().unwrap_or_default();
                current.push(
                    (diagonal + usize::from(byte_a != byte_b))
                        .min(above + 1)
                        .min(left + 1),
                );
            }
            current
        });
    last_row.last().copied().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PublicKey;
    use crate::TEST_APP;
    use crate::test_keys::{ALICE_PK, BOB_PK};
    use amboss_random::MockRandom;
    use std::collections::HashSet;

    /// A seed of `n` in every byte.
    fn seed(n: u8) -> [u8; 32] {
        [n; 32]
    }

    fn cost(memory_kib: u32, passes: u32, lanes: u32) -> FingerprintCost {
        FingerprintCost::try_new(memory_kib, passes, lanes).expect("a cost")
    }

    // Scenario: the fingerprint v2 is Argon2id (v1.3) of the key, SEC1
    // compressed, salted with `<app id>:fp:v2`, cut to ten bytes – what
    // another implementation computes from the same: the vectors are
    // OpenSSL 3.6's (`openssl kdf -keylen 10 -kdfopt hexpass:<key> -kdfopt
    // salt:app.example:fp:v2 -kdfopt iter:<passes> -kdfopt
    // memcost:<KiB> -kdfopt lanes:<lanes> ARGON2ID`).
    #[test]
    fn the_fingerprint_v2_is_argon2id_of_the_key() {
        let key = PublicKey { bytes: BOB_PK };
        for (cost, digest) in [
            (
                cost(8, 1, 1),
                [0x82, 0xE4, 0x86, 0xD3, 0x0B, 0x35, 0x07, 0x07, 0x1F, 0xE0],
            ),
            (
                cost(64, 2, 4),
                [0x29, 0xA3, 0xAB, 0xBA, 0xD0, 0xED, 0xDB, 0xCA, 0xF4, 0x41],
            ),
            (
                FingerprintCost::UNMEASURED,
                [0x18, 0x3F, 0x58, 0xD2, 0x5C, 0x8B, 0x90, 0x3A, 0x2B, 0x49],
            ),
        ] {
            let made = fingerprint_digest_v2(TEST_APP, &key, cost);
            assert_eq!(made, Ok(FingerprintDigest(digest)), "{cost:?}");
        }
    }

    // Scenario: another key, another app or another cost has other words.
    // The words of a digest are the five big-endian u16 of it.
    #[test]
    fn the_fingerprint_v2_is_the_keys_the_apps_and_the_costs() {
        let (alice, bob) = (PublicKey { bytes: ALICE_PK }, PublicKey { bytes: BOB_PK });
        let other_app = AppId::try_new("app.other").expect("an app id");
        let cheap = cost(8, 1, 1);
        let v2 = |app, key: &PublicKey, cost| fingerprint_digest_v2(app, key, cost).expect("v2");
        let bobs = v2(TEST_APP, &bob, cheap);
        assert_ne!(bobs, v2(TEST_APP, &alice, cheap));
        assert_ne!(bobs, v2(other_app, &bob, cheap));
        assert_ne!(bobs, v2(TEST_APP, &bob, cost(16, 1, 1)));

        let words = words_of(&bobs);
        let indices = fingerprint_indices(&bobs).map(|i| word(i as u16).to_string());
        assert_eq!(words.words, indices.to_vec());
    }

    /// Injectivity of index → word: exactly 2^16 entries, no duplicates,
    /// sorted (binary search and type-ahead depend on it), nothing shorter
    /// than three letters (typed entry), lowercase ASCII only.
    #[test]
    fn dictionary_is_a_sorted_u16_space_of_typeable_words() {
        assert_eq!(DICTIONARY.len(), 1 << 16);
        assert!(DICTIONARY.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(
            DICTIONARY
                .iter()
                .all(|w| w.len() >= 3 && w.bytes().all(|b| b.is_ascii_lowercase()))
        );
    }

    // Scenario: the words of a digest are the dictionary's lines at its five
    // big-endian u16 – Bob's v2 digest at the cheapest cost (OpenSSL's,
    // above), its indices by hand, the words read off
    // `sas_wordlist_en.txt`'s lines: a changed dictionary changes every
    // fingerprint, and fails here first.
    #[test]
    fn the_words_of_a_digest_match_the_independent_golden() {
        let digest =
            FingerprintDigest([0x82, 0xE4, 0x86, 0xD3, 0x0B, 0x35, 0x07, 0x07, 0x1F, 0xE0]);
        assert_eq!(
            fingerprint_digest_v2(TEST_APP, &PublicKey { bytes: BOB_PK }, cost(8, 1, 1)),
            Ok(digest)
        );
        assert_eq!(
            fingerprint_indices(&digest),
            [33508, 34515, 2869, 1799, 8160]
        );
        assert_eq!(
            words_of(&digest).words,
            [
                "marmoreal",
                "microtome",
                "autobiographer",
                "antiphonal",
                "chagrinning"
            ]
        );
    }

    #[test]
    fn suggest_walks_the_prefix_in_order_and_honours_the_limit() {
        let all = suggest("zym", 100);
        assert!(!all.is_empty());
        assert!(all.iter().all(|w| w.starts_with("zym")));
        assert!(all.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(suggest("zym", 2).len(), 2);
        assert!(suggest("zzzz", 5).is_empty());
    }

    #[test]
    fn word_index_round_trips_and_rejects_strangers() {
        assert_eq!(word_index(DICTIONARY[4321]), Some(4321));
        assert_eq!(word_index("notaword"), None);
    }

    fn words(list: [&str; FINGERPRINT_WORDS]) -> Fingerprint {
        Fingerprint::from_words(list.map(str::to_string))
    }

    /// Five dictionary words to build pools of.
    fn alice() -> Fingerprint {
        words(["stonewall", "supportable", "timber", "sponging", "brazen"])
    }

    // Scenario: the fingerprint repeats a word — the pool keeps the
    // multiset: `cedar` twice, the other three once, and fifteen decoys
    // that are distinct dictionary words.
    #[test]
    fn pool_holds_each_word_as_often_as_the_fingerprint_does() {
        let repeated = words(["cedar", "lagoon", "harbor", "breeze", "cedar"]);
        let pool = pool_for(&repeated, 20, seed(7));
        assert_eq!(pool.len(), 20);
        let count = |word: &str| pool.iter().filter(|w| *w == word).count();
        assert_eq!(count("cedar"), 2);
        for word in ["lagoon", "harbor", "breeze"] {
            assert_eq!(count(word), 1, "{word}");
        }
        let decoys: Vec<&String> = pool
            .iter()
            .filter(|w| !repeated.words.contains(w))
            .collect();
        assert_eq!(decoys.len(), 15);
        let distinct: HashSet<&String> = decoys.iter().copied().collect();
        assert_eq!(distinct.len(), 15);
        assert!(decoys.iter().all(|w| word_index(w).is_some()));
    }

    // Scenario: over many draws no decoy is a near-miss of Alice's words —
    // never the word itself, never three shared leading letters, never
    // within edit distance two.
    #[test]
    fn pool_decoys_are_never_near_misses() {
        let alice = alice();
        for n in 0..200 {
            let pool = pool_for(&alice, 20, seed(n));
            for decoy in pool.iter().filter(|w| !alice.words.contains(w)) {
                for word in &alice.words {
                    assert_ne!(decoy, word);
                    assert!(!is_near_miss(decoy, word), "seed {n}: {decoy} vs {word}");
                }
            }
        }
    }

    // Scenario: the pool is pure given its seed – the same seed reproduces
    // it, another seed reorders it (fresh decoys per attempt, so nobody
    // learns positions).
    #[test]
    fn pool_is_pure_given_the_seed() {
        let alice = alice();
        let first = pool_for(&alice, 20, seed(1));
        assert_eq!(first, pool_for(&alice, 20, seed(1)));
        assert_ne!(first, pool_for(&alice, 20, seed(2)));
    }

    // Scenario: the bridge's entry draws its seed from the random
    // capability – a scripted mock's seed gives `pool_for`'s pool of the
    // script's bytes, the words in it; two draws of a seeded mock give two
    // pools.
    #[test]
    fn pool_takes_its_seed_from_the_capability() {
        let alice = alice();
        let scripted = MockRandom::scripted([0x0101_0101_0101_0101]);
        assert_eq!(pool(&alice, 20, &scripted), pool_for(&alice, 20, seed(1)));
        let random = MockRandom::seeded(3);
        let first = pool(&alice, 20, &random);
        assert_eq!(first.len(), 20);
        assert!(alice.words.iter().all(|word| first.contains(word)));
        assert_ne!(first, pool(&alice, 20, &random));
    }

    #[test]
    fn pool_below_five_yields_the_words_alone_and_caps_above_the_maximum() {
        let alice = alice();
        let mut pool = pool_for(&alice, 3, seed(1));
        pool.sort();
        let mut expected = alice.words.clone();
        expected.sort();
        assert_eq!(pool, expected);
        assert_eq!(pool_for(&alice, 1000, seed(1)).len(), POOL_MAX);
    }

    #[test]
    fn levenshtein_and_near_miss_goldens() {
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert_eq!(levenshtein("", "abc"), 3);
        assert_eq!(levenshtein("abc", "abc"), 0);
        assert_eq!(levenshtein("cat", "car"), 1);
        assert!(is_near_miss("bookish", "bookkeeping"), "shared prefix");
        assert!(is_near_miss("notable", "quotable"), "edit distance two");
        assert!(!is_near_miss("lagoon", "quotable"));
    }
}
