//! The time, as an app's core learns it: a command that needs "now" takes
//! this effect instead of reading the system clock — the core does no IO,
//! and tests set the time. Implementations (feature `impl`): the system's
//! clock, a mock with a start time of the test's choosing; a network clock
//! could be another.

use amboss_generator::effect;
/// Reading the time is a fast lookup: `inline`, so a command, a query or
/// a view takes this effect as an argument and calls it under its lock.
pub trait ClockEffects {
    /// Now, in milliseconds since 1970-01-01 UTC.
    #[effect(inline)]
    fn now_ms(&self) -> i64;

    /// The device's local offset from UTC in force at `at_ms` (milliseconds
    /// since 1970-01-01 UTC), in seconds east of UTC: daylight saving
    /// included, so a day in March and a day in July of one place answer
    /// differently. The core keeps every instant in UTC and asks only where
    /// a rule is about the local calendar (a day's start, a night).
    #[effect(inline)]
    fn utc_offset_seconds(&self, at_ms: i64) -> i32;
}
