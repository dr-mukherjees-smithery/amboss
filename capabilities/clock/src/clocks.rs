//! The clocks: the system's ([`SystemClock`]) and a test's ([`MockClock`]).

use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use chrono::{Local, Offset, TimeZone};

use crate::ClockEffects;

/// The device's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl ClockEffects for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            })
    }

    /// The OS's timezone at that instant; UTC for an instant no calendar
    /// holds.
    fn utc_offset_seconds(&self, at_ms: i64) -> i32 {
        Local
            .timestamp_millis_opt(at_ms)
            .single()
            .map_or(0, |at| at.offset().fix().local_minus_utc())
    }
}

/// The local offset a [`MockClock`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtcOffsetRule {
    /// The same offset at every instant.
    Fixed(i32),
    /// Daylight saving: `before_seconds` up to `switch_at_ms`,
    /// `after_seconds` from then on.
    Switch {
        before_seconds: i32,
        switch_at_ms: i64,
        after_seconds: i32,
    },
}

impl UtcOffsetRule {
    fn at(self, at_ms: i64) -> i32 {
        match self {
            Self::Fixed(seconds) => seconds,
            Self::Switch {
                before_seconds,
                switch_at_ms,
                after_seconds,
            } => {
                if at_ms < switch_at_ms {
                    before_seconds
                } else {
                    after_seconds
                }
            }
        }
    }
}

/// A test's clock: it starts where the test says (or at the system's now)
/// and runs on with real time, so debounces and timeouts behave as on a
/// device ([`MockClock::new`]) – or stands until the test moves it
/// ([`MockClock::standing`]); [`MockClock::advance`] jumps ahead.
#[derive(Debug)]
pub struct MockClock {
    start_ms: i64,
    pace: Pace,
    advanced_ms: Mutex<i64>,
    offset: UtcOffsetRule,
}

/// How a [`MockClock`]'s time passes between the test's advances.
#[derive(Debug, Clone, Copy)]
enum Pace {
    /// With real time since this instant.
    Runs(Instant),
    /// Not at all.
    Stands,
}

impl MockClock {
    /// Starting at `start_ms` (milliseconds since 1970), or at now, and
    /// running on with real time.
    pub fn new(start_ms: Option<i64>) -> Self {
        Self::paced(
            start_ms.unwrap_or_else(|| SystemClock.now_ms()),
            Pace::Runs(Instant::now()),
        )
    }

    /// Starting at `start_ms` (milliseconds since 1970) and standing
    /// there until the test advances it: no time passes because the
    /// machine is slow, every deadline comes exactly when the test says.
    pub fn standing(start_ms: i64) -> Self {
        Self::paced(start_ms, Pace::Stands)
    }

    fn paced(start_ms: i64, pace: Pace) -> Self {
        Self {
            start_ms,
            pace,
            advanced_ms: Mutex::new(0),
            offset: UtcOffsetRule::Fixed(0),
        }
    }

    /// The clock's place lies `seconds` east of UTC, whatever the instant
    /// (default: UTC).
    pub fn with_utc_offset(self, seconds: i32) -> Self {
        self.with_offset_rule(UtcOffsetRule::Fixed(seconds))
    }

    /// The clock's place changes its offset (daylight saving) as the rule
    /// says.
    pub fn with_offset_rule(mut self, rule: UtcOffsetRule) -> Self {
        self.offset = rule;
        self
    }

    /// The clock jumps `ms` ahead (a day passes in a test).
    pub fn advance(&self, ms: i64) {
        if let Ok(mut advanced) = self.advanced_ms.lock() {
            *advanced += ms;
        }
    }
}

impl Default for MockClock {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ClockEffects for MockClock {
    fn now_ms(&self) -> i64 {
        let elapsed = match self.pace {
            Pace::Runs(started) => i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX),
            Pace::Stands => 0,
        };
        let advanced = self.advanced_ms.lock().map_or(0, |advanced| *advanced);
        self.start_ms
            .saturating_add(elapsed)
            .saturating_add(advanced)
    }

    fn utc_offset_seconds(&self, at_ms: i64) -> i32 {
        self.offset.at(at_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a test starts its clock on a day of its choosing; the clock
    // runs on with real time and jumps when the test advances it.
    #[test]
    fn a_mock_clock_starts_where_the_test_says_and_runs_on() {
        let clock = MockClock::new(Some(1_000_000));
        let first = clock.now_ms();
        assert!((1_000_000..1_000_100).contains(&first), "{first}");
        clock.advance(86_400_000);
        let later = clock.now_ms();
        assert!(later >= first + 86_400_000, "{later}");
    }

    // Scenario: a test that pins its deadlines takes a standing clock: real
    // time passes and the clock does not move; it moves exactly as far as
    // the test advances it, and its offset is set as on a running one.
    #[test]
    fn a_standing_mock_clock_moves_only_when_advanced() {
        let clock = MockClock::standing(1_000_000).with_utc_offset(3_600);
        assert_eq!(clock.now_ms(), 1_000_000);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert_eq!(clock.now_ms(), 1_000_000);
        clock.advance(86_400_000);
        assert_eq!(clock.now_ms(), 87_400_000);
        assert_eq!(clock.utc_offset_seconds(clock.now_ms()), 3_600);
    }

    // Scenario: without a start time the mock is at the system's now.
    #[test]
    fn a_mock_clock_without_a_start_is_at_now() {
        let system = SystemClock.now_ms();
        let mock = MockClock::default().now_ms();
        assert!((mock - system).abs() < 1_000, "{mock} vs {system}");
    }

    // Scenario: a test places the clock east of UTC, or in a place that
    // changes its offset at an instant (daylight saving): the offset answers
    // for the instant asked, not for now.
    #[test]
    fn a_mock_clock_answers_its_offset_per_instant() {
        let fixed = MockClock::default().with_utc_offset(3_600);
        assert_eq!(fixed.utc_offset_seconds(0), 3_600);
        assert_eq!(fixed.utc_offset_seconds(i64::MAX), 3_600);

        let switching = MockClock::default().with_offset_rule(UtcOffsetRule::Switch {
            before_seconds: 3_600,
            switch_at_ms: 1_000,
            after_seconds: 7_200,
        });
        assert_eq!(switching.utc_offset_seconds(999), 3_600);
        assert_eq!(switching.utc_offset_seconds(1_000), 7_200);
        assert_eq!(MockClock::default().utc_offset_seconds(5), 0);
    }

    // Scenario: the system clock answers the OS's offset for the instant
    // asked: within what a timezone can be, the same twice, and the one
    // chrono reads (a device check compares it with Dart's
    // `DateTime.now().timeZoneOffset`).
    #[test]
    fn the_system_clock_answers_the_os_offset_for_an_instant() {
        let now = SystemClock.now_ms();
        let offset = SystemClock.utc_offset_seconds(now);
        assert!((-14 * 3_600..=14 * 3_600).contains(&offset), "{offset}");
        assert_eq!(offset, SystemClock.utc_offset_seconds(now));
        let expected = Local
            .timestamp_millis_opt(now)
            .single()
            .map(|at| at.offset().fix().local_minus_utc());
        assert_eq!(Some(offset), expected);
    }
}
