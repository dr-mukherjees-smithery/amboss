//! How the app state's saving stands: what a shell tells its user
//! ([`SaveStanding`]), and the runtime's record behind it – whether the
//! last write failed, since when and how often, whether the user paused
//! the saving, and the store's reserve of space.
//!
//! The record is one sum beside the store's [`Reserve`]; the standing is
//! derived from the two, never stored. A pause exists only over a
//! failure, a failure always has its first time and its count.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use amboss_persistence::{FailureKind, Reserve};

use crate::jobs::RUN_REST;

/// How often the runtime tries to make a spent reserve again, and how
/// long a write waits for its next try at the longest – after every
/// failure that lasts until the user acts, where the try is only how the
/// runtime finds out that they did. The pace unless the app's
/// [`crate::RuntimeConfig`] sets another.
pub const RESERVE_PACE: Duration = Duration::from_secs(60);

/// A failure that may pass is tried again after [`RUN_REST`], then after
/// twice that with every failed try – up to the reserve's pace; more
/// doublings than these are not counted (an hour passed long before).
const DOUBLINGS: u32 = 16;

pub use amboss_core::saving::{FailedSave, SaveStanding, UnsoundSpell};

/// How the app state's writing stands ([`crate::Runtime::app_state_save`])
/// – for a shell that tells its user about changes not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppStateSave {
    /// Changes wait to be written.
    pub unsaved: bool,
    /// How long ago the store last held all there was to write: the last
    /// write that landed, the load before any. Counted on a clock that
    /// stands still while the device sleeps – for the user,
    /// [`FailedSave::since_ms`] is the time.
    pub saved_ago: Duration,
    /// What to tell the user.
    pub standing: SaveStanding,
}

impl AppStateSave {
    /// What the last write's failure means to one who would try again;
    /// None: no write failed since the last one that landed.
    pub fn failure(&self) -> Option<FailureKind> {
        self.standing.failed().map(|failed| failed.kind)
    }
}

/// How long after a failed write the next is tried: a failure that lasts
/// until the user acts after `pace` (the reserve's); one that may pass
/// after [`RUN_REST`], doubled with every failed try, up to `pace`.
fn retry_after(failed: &FailedSave, pace: Duration) -> Duration {
    match failed.kind {
        FailureKind::Lasting(_) => pace,
        FailureKind::Passing => {
            let doublings = failed.tries.get().saturating_sub(1).min(DOUBLINGS);
            RUN_REST
                .saturating_mul(2_u32.saturating_pow(doublings))
                .min(pace)
        }
    }
}

/// Whether writes land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Saving {
    /// The last write landed, or none was needed yet.
    Landing,
    /// The last write failed; the next is tried at `retry_at`.
    Failing {
        failed: FailedSave,
        retry_at: Instant,
    },
    /// The last write failed and the user paused the saving.
    Paused(FailedSave),
}

/// The runtime's record of the saving: whether writes land, and the
/// store's reserve.
#[derive(Debug)]
pub(crate) struct SaveRecord {
    saving: Saving,
    reserve: Reserve,
    /// When the reserve was last spent, or tried to be made again – at
    /// the store's open first.
    reserve_tended_at: Instant,
    /// The reserve's pace ([`RESERVE_PACE`], or the app's).
    pace: Duration,
}

impl SaveRecord {
    /// The record of a store just opened, whose reserve stands as
    /// `reserve` and is tended at `pace`.
    pub(crate) fn new(reserve: Reserve, now: Instant, pace: Duration) -> Self {
        Self {
            saving: Saving::Landing,
            reserve,
            reserve_tended_at: now,
            pace,
        }
    }

    pub(crate) fn reserve(&self) -> Reserve {
        self.reserve
    }

    /// A failure first; else a spent reserve – the storage is full, with
    /// everything written.
    pub(crate) fn standing(&self) -> SaveStanding {
        match (self.saving, self.reserve) {
            (Saving::Failing { failed, .. }, _) => SaveStanding::NotSaved(failed),
            (Saving::Paused(failed), _) => SaveStanding::Paused(failed),
            (Saving::Landing, Reserve::Spent) => SaveStanding::StorageFull,
            (Saving::Landing, Reserve::Kept | Reserve::None) => SaveStanding::Sound,
        }
    }

    /// Whether the last write failed and the next is still tried.
    pub(crate) fn is_failing(&self) -> bool {
        matches!(self.saving, Saving::Failing { .. })
    }

    pub(crate) fn is_paused(&self) -> bool {
        matches!(self.saving, Saving::Paused(_))
    }

    /// When the write that failed is tried again; None: none failed, or
    /// the saving is paused.
    pub(crate) fn retry_at(&self) -> Option<Instant> {
        match self.saving {
            Saving::Failing { retry_at, .. } => Some(retry_at),
            Saving::Landing | Saving::Paused(_) => None,
        }
    }

    /// When a spent reserve is tried to be made again: its pace
    /// after it was last tended – never while a write fails, the space
    /// is the write's first. None: nothing to make.
    pub(crate) fn restore_due_at(&self) -> Option<Instant> {
        (self.saving == Saving::Landing && self.reserve == Reserve::Spent)
            .then(|| self.reserve_tended_at + self.pace)
    }

    /// A write failed at `now`, `now_ms` on the wall clock: the first
    /// since one landed dates the failure, every one counts. A paused
    /// saving stays paused (the write was on its way when the pause came).
    pub(crate) fn failed(&mut self, kind: FailureKind, now: Instant, now_ms: i64) {
        let before = match self.saving {
            Saving::Landing => None,
            Saving::Failing { failed, .. } | Saving::Paused(failed) => Some(failed),
        };
        let failed = FailedSave {
            kind,
            since_ms: before.map_or(now_ms, |before| before.since_ms),
            tries: before.map_or(NonZeroU32::MIN, |before| before.tries.saturating_add(1)),
        };
        self.saving = if self.is_paused() {
            Saving::Paused(failed)
        } else {
            Saving::Failing {
                failed,
                retry_at: now + retry_after(&failed, self.pace),
            }
        };
    }

    /// A write landed: no failure is left, and no pause over one.
    pub(crate) fn landed(&mut self) {
        self.saving = Saving::Landing;
    }

    /// The reserve stands as `reserve` since `now`: given up for a write,
    /// or tried to be made again.
    pub(crate) fn reserve_tended(&mut self, reserve: Reserve, now: Instant) {
        self.reserve = reserve;
        self.reserve_tended_at = now;
    }

    /// The user pauses the saving: a failing one is tried no more.
    /// Anything else is left as it is – there is nothing to pause.
    pub(crate) fn pause(&mut self) {
        if let Saving::Failing { failed, .. } = self.saving {
            self.saving = Saving::Paused(failed);
        }
    }

    /// The user resumes the saving: the failure stands as it was counted,
    /// its next try is due at `now`.
    pub(crate) fn resume(&mut self, now: Instant) {
        if let Saving::Paused(failed) = self.saving {
            self.saving = Saving::Failing {
                failed,
                retry_at: now,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use amboss_persistence::LastingCause;

    use super::*;

    const NO_SPACE: FailureKind = FailureKind::Lasting(LastingCause::NoSpace);

    fn seconds(count: u64) -> Duration {
        Duration::from_secs(count)
    }

    // Scenario: the storage is full and stays so: after each failed write
    // the next is tried a minute later. A store that is only busy is
    // tried again after 1 s, 2 s, 4 s … – never later than a minute.
    #[test]
    fn a_lasting_failure_is_tried_again_after_a_minute_a_passing_one_sooner() {
        let start = Instant::now();
        let mut full = SaveRecord::new(Reserve::None, start, RESERVE_PACE);
        assert_eq!(full.retry_at(), None, "nothing failed yet");
        full.failed(NO_SPACE, start, 1_000);
        assert_eq!(full.retry_at(), Some(start + RESERVE_PACE));
        let later = start + RESERVE_PACE;
        full.failed(NO_SPACE, later, 61_000);
        assert_eq!(full.retry_at(), Some(later + RESERVE_PACE));

        let mut busy = SaveRecord::new(Reserve::None, start, RESERVE_PACE);
        let waits: Vec<u64> = (0..9)
            .map(|_| {
                busy.failed(FailureKind::Passing, start, 1_000);
                busy.retry_at()
                    .map_or(0, |retry| retry.duration_since(start).as_secs())
            })
            .collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60]);

        busy.landed();
        assert_eq!(busy.retry_at(), None);
        busy.failed(FailureKind::Passing, start, 2_000);
        assert_eq!(
            busy.retry_at(),
            Some(start + seconds(1)),
            "a new failure starts anew"
        );
    }

    // Scenario: three writes fail, the first at 14:02; then one lands.
    // The standing names the last failure's kind, the first's time and
    // the count; landed, nothing is left of it – and the next failure is
    // dated and counted anew.
    #[test]
    fn a_failure_is_dated_by_its_first_write_and_counts_every_try() {
        let start = Instant::now();
        let mut record = SaveRecord::new(Reserve::None, start, RESERVE_PACE);
        record.failed(FailureKind::Passing, start, 1_402);
        record.failed(FailureKind::Passing, start, 1_403);
        record.failed(NO_SPACE, start, 1_404);
        assert_eq!(
            record.standing(),
            SaveStanding::NotSaved(FailedSave {
                kind: NO_SPACE,
                since_ms: 1_402,
                tries: NonZeroU32::new(3).expect("three"),
            })
        );
        record.landed();
        assert_eq!(record.standing(), SaveStanding::Sound);
        record.failed(NO_SPACE, start, 1_500);
        assert_eq!(
            record.standing().failed(),
            Some(FailedSave {
                kind: NO_SPACE,
                since_ms: 1_500,
                tries: NonZeroU32::MIN,
            })
        );
    }

    // Scenario: the write fails, the user pauses the saving: the failure
    // stands as counted, no try is due. A write that was on its way when
    // the pause came fails: counted, still paused. Resumed, the next try
    // is due at once. Pausing a sound saving pauses nothing.
    #[test]
    fn a_pause_keeps_the_failure_and_a_resume_makes_it_due() {
        let start = Instant::now();
        let mut record = SaveRecord::new(Reserve::None, start, RESERVE_PACE);
        record.pause();
        assert_eq!(
            record.standing(),
            SaveStanding::Sound,
            "nothing fails: nothing to pause"
        );
        assert!(!record.is_paused());

        record.failed(NO_SPACE, start, 5_000);
        let failed = record.standing().failed().expect("a failure");
        record.pause();
        assert_eq!(record.standing(), SaveStanding::Paused(failed));
        assert_eq!(record.retry_at(), None, "paused: no try is due");

        record.failed(NO_SPACE, start + seconds(1), 6_000);
        let counted = FailedSave {
            tries: NonZeroU32::new(2).expect("two"),
            ..failed
        };
        assert_eq!(record.standing(), SaveStanding::Paused(counted));

        let resumed = start + seconds(600);
        record.resume(resumed);
        assert_eq!(record.standing(), SaveStanding::NotSaved(counted));
        assert_eq!(record.retry_at(), Some(resumed), "due at once");

        record.pause();
        record.landed();
        assert_eq!(
            record.standing(),
            SaveStanding::Sound,
            "a write that lands ends the pause"
        );
    }

    // Scenario: the standing a shell reads. A reserve whole or none kept,
    // nothing failing: sound. The reserve spent, everything written: the
    // storage is full. A write failing: not saved, whatever the reserve.
    #[test]
    fn the_standing_follows_the_failure_then_the_reserve() {
        let start = Instant::now();
        for reserve in [Reserve::None, Reserve::Kept] {
            assert_eq!(
                SaveRecord::new(reserve, start, RESERVE_PACE).standing(),
                SaveStanding::Sound
            );
        }
        let mut record = SaveRecord::new(Reserve::Spent, start, RESERVE_PACE);
        assert_eq!(record.standing(), SaveStanding::StorageFull);
        record.failed(NO_SPACE, start, 1);
        assert!(matches!(record.standing(), SaveStanding::NotSaved(_)));
        record.landed();
        assert_eq!(record.standing(), SaveStanding::StorageFull);
        record.reserve_tended(Reserve::Kept, start);
        assert_eq!(record.standing(), SaveStanding::Sound);
    }

    // Scenario: a write spent the reserve. It is not made again in that
    // run, nor before a minute passed; then it is tried – once: a try
    // that found the storage still full waits a minute again. While a
    // write fails it is not tried at all; made again, there is nothing
    // left to try.
    #[test]
    fn a_spent_reserve_is_tried_again_by_its_pace() {
        let start = Instant::now();
        let mut record = SaveRecord::new(Reserve::Kept, start, RESERVE_PACE);
        assert_eq!(record.restore_due_at(), None, "whole: nothing to make");

        let spent = start + seconds(10);
        record.reserve_tended(Reserve::Spent, spent);
        assert_eq!(record.restore_due_at(), Some(spent + RESERVE_PACE));

        let tried = spent + RESERVE_PACE;
        record.reserve_tended(Reserve::Spent, tried);
        assert_eq!(
            record.restore_due_at(),
            Some(tried + RESERVE_PACE),
            "still full: a minute again"
        );

        record.failed(NO_SPACE, tried, 1);
        assert_eq!(
            record.restore_due_at(),
            None,
            "the space is the write's first"
        );
        record.landed();
        assert_eq!(record.restore_due_at(), Some(tried + RESERVE_PACE));

        record.reserve_tended(Reserve::Kept, tried + RESERVE_PACE);
        assert_eq!(record.restore_due_at(), None);

        let never_made = SaveRecord::new(Reserve::Spent, start, RESERVE_PACE);
        assert_eq!(
            never_made.restore_due_at(),
            Some(start + RESERVE_PACE),
            "not made at the open: tried a minute later"
        );
    }
}
