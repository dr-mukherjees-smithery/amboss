//! The generators: the system's ([`SystemRandom`]) and a test's
//! ([`MockRandom`]).

use std::fmt::Display;
use std::sync::{Mutex, PoisonError};

use rand_chacha::ChaCha12Rng;
use rand_chacha::rand_core::{RngCore, SeedableRng};

use crate::RandomEffects;

/// The device's randomness: every draw is the operating system's, through
/// `getrandom` – cryptographically secure, whatever a caller draws for (a
/// nonce, an id, a key's seed). This crate keeps no generator: nothing to
/// seed, to reseed, or to be duplicated by a fork.
///
/// What `getrandom` 0.3 calls, read in its source: on iOS (Mac Catalyst and
/// the simulator too) CommonCrypto's `CCRandomGenerateBytes`; on macOS
/// `getentropy`; on Android `getrandom(2)`, and where libc or the kernel has
/// none (before API 23) `/dev/urandom`, read only once `/dev/random` says the
/// kernel's generator is seeded – the same kernel generator, nothing weaker.
/// Pure Rust, no Swift or Kotlin.
///
/// `getentropy` enters the kernel at every draw; `CCRandomGenerateBytes`
/// does not: counted on macOS 26, one system call in 200 000 draws. So on
/// iOS the OS's answer may come from a generator Apple's library keeps in
/// the process (corecrypto's `ccrng()`; how that is seeded and reseeded was
/// not checked). Not counted on a phone.
///
/// A draw takes under a microsecond: 0.9 µs for a seed of 32 bytes, 0.8 µs
/// for a `u64` (release, Apple M3 Max, macOS 26; `what_a_draw_costs`), 0.23
/// µs for 32 bytes of `CCRandomGenerateBytes` on that Mac; not measured on a
/// phone. Fast enough for `inline`; a function that draws many values takes
/// one [`RandomEffects::seed`] and makes its own generator of it.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRandom;

impl RandomEffects for SystemRandom {
    /// # Panics
    ///
    /// When the OS gives no random bytes. The contract has no error, and
    /// there is no value to go on with: zeros or a weaker generator's bytes
    /// would become a key or a nonce that looks like any other. A panic is
    /// the one end in which nobody gets bytes (`rand::rng()`, drawn from
    /// before, panicked too – at a failed first seed and at a failed
    /// reseed). It is the exception to "no panic in production code", a
    /// rule that is there because a panicking step loses its models'
    /// unsaved changes. That is what it costs here: in a command the
    /// runtime catches it, reloads the models and refuses the step as
    /// panicked; in a view, a query or a shell function no model changed,
    /// and the byte transport tells the call as not made. An `abort` would
    /// lose the app, a retry would hold the models' locks for as long as
    /// the OS refuses. An app built with `panic = "abort"` aborts.
    fn fill_bytes(&self, bytes: &mut [u8]) {
        fill_from(bytes, getrandom::fill);
    }
}

/// `bytes` filled by `source`, or a panic: what a source that failed left
/// in them is never handed on.
fn fill_from<E: Display>(bytes: &mut [u8], source: impl FnOnce(&mut [u8]) -> Result<(), E>) {
    if let Err(error) = source(bytes) {
        panic!("the OS gave no random bytes: {error}");
    }
}

/// A test's randomness, the same at every run: a seeded stream or a script.
/// Never for a release: what it draws is known.
#[derive(Debug)]
pub struct MockRandom {
    draws: Mutex<Draws>,
}

#[derive(Debug)]
enum Draws {
    Seeded(Box<ChaCha12Rng>),
    Scripted { values: Vec<u64>, next: usize },
}

impl MockRandom {
    /// ChaCha12 from `seed`: one seed, one stream – pinned by a test, so an
    /// update of `rand_chacha` that changed it would not pass unnoticed.
    pub fn seeded(seed: u64) -> Self {
        Self::with(Draws::Seeded(Box::new(ChaCha12Rng::seed_from_u64(seed))))
    }

    /// The values in order: each [`RandomEffects::next_u64`] the next one,
    /// from the start again once they ran out. Bytes are drawn a value at a
    /// time, its little-endian bytes – a fill of a length that is no
    /// multiple of eight drops the rest of its last value. No values: zeros.
    pub fn scripted(values: impl IntoIterator<Item = u64>) -> Self {
        Self::with(Draws::Scripted {
            values: values.into_iter().collect(),
            next: 0,
        })
    }

    fn with(draws: Draws) -> Self {
        Self {
            draws: Mutex::new(draws),
        }
    }
}

impl RandomEffects for MockRandom {
    fn fill_bytes(&self, bytes: &mut [u8]) {
        let mut draws = self.draws.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *draws {
            Draws::Seeded(generator) => generator.fill_bytes(bytes),
            Draws::Scripted { values, next } => {
                for chunk in bytes.chunks_mut(8) {
                    let value = values.get(*next).copied().unwrap_or_default();
                    *next = if *next + 1 < values.len() {
                        *next + 1
                    } else {
                        0
                    };
                    chunk
                        .iter_mut()
                        .zip(value.to_le_bytes())
                        .for_each(|(byte, drawn)| *byte = drawn);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: the device's generator fills every byte it is given and
    // two draws differ – 256 bits alike by chance is no outcome a test sees.
    #[test]
    fn the_system_draws_fresh_bytes() {
        let random = SystemRandom;
        let (first, second) = (random.seed(), random.seed());
        assert_ne!(first, second);
        let mut long = [0u8; 1000];
        random.fill_bytes(&mut long);
        assert!(long.iter().any(|byte| *byte != 0));
        assert_ne!(random.next_u64(), random.next_u64());
    }

    // Scenario: the OS's answer is handed on as it is.
    #[test]
    fn what_the_source_fills_is_what_is_drawn() {
        let mut bytes = [0; 4];
        fill_from(&mut bytes, |into| {
            into.copy_from_slice(&[1, 2, 3, 4]);
            Ok::<(), &str>(())
        });
        assert_eq!(bytes, [1, 2, 3, 4]);
    }

    // Scenario: the OS refuses, half the bytes written – the draw panics: it
    // never ends with bytes, neither the half nor zeros nor a weaker
    // generator's. The panic's message names the OS's reason.
    #[test]
    fn a_source_that_fails_never_ends_in_bytes() {
        let drawn = std::panic::catch_unwind(|| {
            let mut bytes = [0; 4];
            fill_from(&mut bytes, |into| {
                into[..2].copy_from_slice(&[1, 2]);
                Err("no entropy")
            });
            bytes
        });
        let message = drawn.map_err(|payload| payload.downcast_ref::<String>().cloned());
        assert_eq!(
            message,
            Err(Some("the OS gave no random bytes: no entropy".to_string()))
        );
    }

    // Scenario: a fill of nothing and one longer than a single call to the
    // OS may be (256 bytes for macOS's `getentropy`) both end; the long one
    // is filled to its end – a stretch of 32 zero bytes by chance is no
    // outcome a test sees.
    #[test]
    fn the_system_fills_any_length_to_its_end() {
        SystemRandom.fill_bytes(&mut []);
        let mut long = vec![0; 10_000];
        SystemRandom.fill_bytes(&mut long);
        assert!(
            long.chunks(32)
                .all(|chunk| chunk.len() < 32 || chunk.iter().any(|b| *b != 0))
        );
        assert!(long[9_968..].iter().any(|byte| *byte != 0));
    }

    // What a draw costs on the machine it runs on.
    #[test]
    #[ignore = "a measurement: run with --release -- --ignored --nocapture"]
    fn what_a_draw_costs() {
        const DRAWS: u32 = 200_000;
        fn ns<T>(draw: impl Fn() -> T) -> u128 {
            let started = std::time::Instant::now();
            for _ in 0..DRAWS {
                std::hint::black_box(draw());
            }
            started.elapsed().as_nanos() / u128::from(DRAWS)
        }
        let random = SystemRandom;
        for _ in 0..5 {
            let seed = ns(|| random.seed());
            let next = ns(|| random.next_u64());
            println!("seed (32 bytes) {seed} ns, next_u64 (8 bytes) {next} ns");
        }
    }

    // Scenario: a test seeds the mock and gets the same stream at every
    // run; another seed, another stream.
    #[test]
    fn a_seeded_mock_repeats_its_stream() {
        let draw = |seed| {
            let random = MockRandom::seeded(seed);
            (random.next_u64(), random.seed())
        };
        assert_eq!(draw(7), draw(7));
        assert_ne!(draw(7), draw(8));
    }

    // Golden: the bytes of three seeds, computed independently (Python: the
    // seed stretched by PCG32 as rand_core 0.9's `seed_from_u64` does, then
    // ChaCha12). Apps' tests hold pools drawn from seeded mocks: a changed
    // stream fails here first. Five bytes drawn use up two 32-bit words.
    #[test]
    fn a_seeded_mocks_stream_is_pinned() {
        for (seed, first, five, after, tail) in [
            (
                0,
                0xbb2a_3fb2_cd2c_6f7f,
                [123, 105, 39, 142, 148],
                0x069d_c102_cf31_0a16,
                [
                    53, 137, 74, 171, 114, 189, 198, 79, 223, 75, 109, 6, 228, 53, 108, 201,
                ],
            ),
            (
                7,
                0x07c2_e0e9_6aa8_fbbe,
                [134, 95, 126, 36, 232],
                0x2484_3246_0f8b_bccd,
                [
                    245, 237, 16, 162, 51, 204, 176, 24, 205, 151, 252, 142, 135, 96, 133, 215,
                ],
            ),
            (
                u64::MAX,
                0x0fa7_9848_2e3d_5fb8,
                [158, 70, 18, 65, 180],
                0x12a4_3d6f_65c6_1658,
                [
                    253, 204, 49, 67, 229, 82, 157, 183, 50, 80, 205, 104, 19, 112, 233, 236,
                ],
            ),
        ] {
            let random = MockRandom::seeded(seed);
            assert_eq!(random.next_u64(), first, "seed {seed}");
            let mut drawn = [0; 5];
            random.fill_bytes(&mut drawn);
            assert_eq!(drawn, five, "seed {seed}");
            assert_eq!(random.next_u64(), after, "seed {seed}");
            let mut long = [0; 1000];
            MockRandom::seeded(seed).fill_bytes(&mut long);
            assert_eq!(long[984..], tail, "seed {seed}");
        }
    }

    // Scenario: a scripted mock hands its values in order and starts over;
    // its bytes are the values' little-endian bytes.
    #[test]
    fn a_scripted_mock_hands_its_values_in_order_and_around() {
        let random = MockRandom::scripted([1, 2, 3]);
        let drawn: Vec<u64> = (0..5).map(|_| random.next_u64()).collect();
        assert_eq!(drawn, [1, 2, 3, 1, 2]);

        let random = MockRandom::scripted([0x0807_0605_0403_0201, 0x1817_1615_1413_1211]);
        let mut bytes = [0; 11];
        random.fill_bytes(&mut bytes);
        assert_eq!(bytes, [1, 2, 3, 4, 5, 6, 7, 8, 0x11, 0x12, 0x13]);
        assert_eq!(random.next_u64(), 0x0807_0605_0403_0201);
    }

    #[test]
    fn a_scripted_seed_is_four_values() {
        let random = MockRandom::scripted([1, 2, 3, 4]);
        let seed = random.seed();
        let expected: Vec<u8> = [1u64, 2, 3, 4]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(seed.as_slice(), expected.as_slice());
    }

    #[test]
    fn an_empty_script_draws_zeros() {
        let random = MockRandom::scripted([]);
        assert_eq!(random.next_u64(), 0);
        assert_eq!(random.seed(), [0; 32]);
    }
}
