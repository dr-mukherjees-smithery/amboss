//! Randomness, as an app's core draws it: a command, a view or a shell
//! function that needs random values takes this effect instead of drawing
//! them itself – the core does no IO, a pure function stays pure given what
//! it is handed, and tests choose the values. Implementations (feature
//! `impl`): the operating system's generator, a mock seeded or scripted by
//! the test.

use amboss_generator::effect;

/// Drawing random bytes is fast and asks nobody: `inline`, so a command, a
/// query, a view or a shell function takes this effect as an argument and
/// calls it under its lock.
pub trait RandomEffects {
    /// Fills `bytes` with random bytes.
    #[effect(inline)]
    fn fill_bytes(&self, bytes: &mut [u8]);

    /// A random `u64`: eight bytes of [`RandomEffects::fill_bytes`],
    /// little-endian.
    #[effect(inline)]
    fn next_u64(&self) -> u64 {
        let mut bytes = [0; 8];
        self.fill_bytes(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    /// Thirty-two random bytes, the seed of a pure function's own
    /// generator: the function is then pure given the seed.
    #[effect(inline)]
    fn seed(&self) -> [u8; 32] {
        let mut seed = [0; 32];
        self.fill_bytes(&mut seed);
        seed
    }
}
