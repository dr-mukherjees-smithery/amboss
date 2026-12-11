//! [`SystemRng`]: the system's generator for code that takes a `rand_core`
//! 0.6 generator.

use rand_core::{CryptoRng, Error, RngCore, impls};

use crate::{RandomEffects, SystemRandom};

/// [`SystemRandom`] as a `rand_core` 0.6 generator, the one `p256` 0.13
/// draws a key with (`SecretKey::random(&mut SystemRng)`). It holds nothing
/// and adds nothing: every draw is the capability's, and panics where that
/// does – `try_fill_bytes` too, so no caller can pass over a failed draw.
///
/// There is none for [`MockRandom`](crate::MockRandom): a key drawn from a
/// known stream would be a known key.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRng;

impl RngCore for SystemRng {
    fn next_u32(&mut self) -> u32 {
        impls::next_u32_via_fill(self)
    }

    fn next_u64(&mut self) -> u64 {
        SystemRandom.next_u64()
    }

    fn fill_bytes(&mut self, bytes: &mut [u8]) {
        SystemRandom.fill_bytes(bytes);
    }

    fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), Error> {
        self.fill_bytes(bytes);
        Ok(())
    }
}

impl CryptoRng for SystemRng {}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled_to_its_end(bytes: &[u8]) -> bool {
        bytes.chunks(32).all(|chunk| chunk.iter().any(|b| *b != 0))
    }

    // Scenario: a fill reaches the last byte, through both calls and for a
    // length over what one call to the OS gives – a stretch of 32 zero bytes
    // by chance is no outcome a test sees. A fill of nothing ends.
    #[test]
    fn both_fills_reach_the_last_byte() {
        let mut rng = SystemRng;
        let mut bytes = vec![0; 9_600];
        rng.fill_bytes(&mut bytes);
        assert!(filled_to_its_end(&bytes));
        let mut bytes = vec![0; 9_600];
        rng.try_fill_bytes(&mut bytes).expect("filled");
        assert!(filled_to_its_end(&bytes));
        rng.fill_bytes(&mut []);
    }

    // Scenario: two draws of the same kind differ – 128 bits alike by chance
    // is no outcome a test sees; nor are four of 32 bits alike.
    #[test]
    fn two_draws_differ() {
        let mut rng = SystemRng;
        let mut fill = || {
            let mut bytes = [0; 16];
            rng.fill_bytes(&mut bytes);
            bytes
        };
        assert_ne!(fill(), fill());
        let mut try_fill = || {
            let mut bytes = [0; 16];
            rng.try_fill_bytes(&mut bytes).expect("filled");
            bytes
        };
        assert_ne!(try_fill(), try_fill());
        let long = |_| SystemRng.next_u64();
        assert_ne!([(); 2].map(long), [(); 2].map(long));
        let short = |_| SystemRng.next_u32();
        assert_ne!([(); 4].map(short), [(); 4].map(short));
    }

    // Scenario: the halves of a drawn number both move – none is a smaller
    // draw widened. 64 draws whose one half stays zero are no outcome a test
    // sees.
    #[test]
    fn a_number_is_random_in_all_its_bits() {
        let seen = (0..64).fold(0, |bits, _| bits | SystemRng.next_u64());
        assert_eq!(seen, u64::MAX);
        let seen = (0..64).fold(0, |bits, _| bits | SystemRng.next_u32());
        assert_eq!(seen, u32::MAX);
    }

    // Scenario: p256's way of asking – a generator taken as `&mut impl
    // CryptoRngCore` – takes it.
    #[test]
    fn it_is_a_generator_a_key_may_be_drawn_from() {
        fn key(rng: &mut impl rand_core::CryptoRngCore) -> [u8; 32] {
            let mut bytes = [0; 32];
            rng.fill_bytes(&mut bytes);
            bytes
        }
        assert_ne!(key(&mut SystemRng), key(&mut SystemRng));
    }
}
