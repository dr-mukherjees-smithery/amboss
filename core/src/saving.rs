//! How the app state's saving stands, as the core sees it: the runtime's
//! [`SaveStanding`], which a view may borrow (`saving: &SaveStanding`) –
//! the generated `AppState` holds the last the runtime told
//! ([`SaveStandingShown`]), and a view that borrows it is stale whenever it
//! changes –, the unsound spell it is of ([`UnsoundSpell`], borrowed
//! beside it), and what a command may ask of the saving
//! ([`SavingRequest`]): data in its outcome, which the runtime carries out
//! after the step.

use std::num::NonZeroU32;

use amboss_persistence::FailureKind;

/// What a shell tells its user about the app state's saving (the
/// runtime's `app_state_save`, `on_app_state_save_changed`; a view's
/// `saving: &SaveStanding`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SaveStanding {
    /// Written, or waiting for its pace; the reserve whole, or none kept.
    #[default]
    Sound,
    /// Everything is written; the reserve is spent – the storage is full.
    StorageFull,
    /// The last write failed; the runtime tries again by its pace.
    NotSaved(FailedSave),
    /// The last write failed and the user paused the saving (the runtime's
    /// `pause_app_state_saving`, or a command's
    /// [`SavingRequest::Pause`]): no write is tried until it is resumed, or
    /// the app starts again.
    Paused(FailedSave),
}

impl SaveStanding {
    /// The writes that failed since the last one that landed, tried
    /// again or paused; None: none failed.
    pub fn failed(&self) -> Option<FailedSave> {
        match self {
            Self::NotSaved(failed) | Self::Paused(failed) => Some(*failed),
            Self::Sound | Self::StorageFull => None,
        }
    }
}

/// The writes that failed since the last one that landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailedSave {
    /// What the last failure means to one who would try again.
    pub kind: FailureKind,
    /// When the first of them failed: the system's wall clock, epoch
    /// milliseconds – it goes on while the device sleeps, so a shell
    /// shows the time since as its own now less this.
    pub since_ms: i64,
    /// How many failed since.
    pub tries: NonZeroU32,
}

/// Which unsound spell the saving is in, as told: a serial counted up each
/// time the standing told leaves [`SaveStanding::Sound`]. One spell is
/// every standing told from then until it is sound again – the storage
/// full, not saved, paused, in any order. While sound it names the spell
/// before (none yet: 0); the standing says that spell is over. A view
/// borrows it beside the standing (`spell: &UnsoundSpell`) and shows its
/// serial; what the user answered about a spell – a "Solved" that did not
/// solve it – is kept with the serial the answer carried back, and needs
/// no clearing: a later spell has another.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct UnsoundSpell(u32);

impl UnsoundSpell {
    /// The serial a shell shows and an event carries back.
    pub fn serial(self) -> u32 {
        self.0
    }

    /// The spell after this one; after `u32::MAX` spells the count starts
    /// over – a spell is told apart from the ones just before it.
    fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// The spell an event carried back, by its serial.
impl From<u32> for UnsoundSpell {
    fn from(serial: u32) -> Self {
        Self(serial)
    }
}

/// The standing a view reads: the last the runtime told, and its
/// [`UnsoundSpell`], kept in the generated `AppState` beside the models –
/// under no model's lock. The runtime sets it as it tells the app's
/// listener; a view borrows a copy.
#[derive(Debug, Default)]
pub struct SaveStandingShown(parking_lot::RwLock<Shown>);

/// The standing last told and the spell it is of.
#[derive(Debug, Default)]
struct Shown {
    standing: SaveStanding,
    spell: UnsoundSpell,
}

impl SaveStandingShown {
    /// The standing last told.
    pub fn get(&self) -> SaveStanding {
        self.0.read().standing
    }

    /// The unsound spell of the standing last told.
    pub fn spell(&self) -> UnsoundSpell {
        self.0.read().spell
    }

    /// The standing told now – one that leaves [`SaveStanding::Sound`]
    /// begins the next spell; whether it differs from the last.
    pub fn set(&self, standing: SaveStanding) -> bool {
        let mut shown = self.0.write();
        let changed = shown.standing != standing;
        if shown.standing == SaveStanding::Sound && standing != SaveStanding::Sound {
            shown.spell = shown.spell.next();
        }
        shown.standing = standing;
        changed
    }
}

/// What a command asks of the app state's saving, in its outcome
/// (`EventOutcome::plan().pause_app_state_saving()`): the runtime carries
/// it out after the step, as the user's button would. A command that
/// fails asks nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavingRequest {
    /// Pause a failing save: no write is tried until it is resumed – not
    /// by a flush on the way out either. Over a save that does not fail it
    /// changes nothing.
    Pause,
    /// Resume a paused save: its next write is tried at once.
    Resume,
    /// Check the saving now, as the user's "Solved" does (the runtime's
    /// `check_app_state_saving`): a failing write is tried at once,
    /// whatever its next try's time, and a spent reserve made again,
    /// whatever its pace. A sound saving is left as it is; a paused one
    /// too – paused means paused, [`SavingRequest::Resume`] ends it.
    Check,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed() -> FailedSave {
        FailedSave {
            kind: FailureKind::Passing,
            since_ms: 1_795_000_000_000,
            tries: NonZeroU32::MIN,
        }
    }

    // Scenario: the storage fills – everything saved, the reserve spent:
    // the first unsound spell. A write fails, the user pauses and resumes
    // it, the write fails again: still that spell, whatever the order of
    // the unsound standings. The saving is sound again: the spell named
    // stays the last one – the standing says it is over. The next
    // trouble, a failed write and then a full storage, is a new spell.
    #[test]
    fn a_spell_is_counted_each_time_the_standing_leaves_sound() {
        let shown = SaveStandingShown::default();
        assert_eq!(shown.spell(), UnsoundSpell::default(), "no spell yet");
        let spells: Vec<u32> = [
            SaveStanding::StorageFull,
            SaveStanding::NotSaved(failed()),
            SaveStanding::Paused(failed()),
            SaveStanding::NotSaved(failed()),
            SaveStanding::Sound,
            SaveStanding::NotSaved(failed()),
            SaveStanding::StorageFull,
            SaveStanding::Sound,
            SaveStanding::Sound,
            SaveStanding::StorageFull,
        ]
        .into_iter()
        .map(|standing| {
            shown.set(standing);
            shown.spell().serial()
        })
        .collect();
        assert_eq!(spells, [1, 1, 1, 1, 1, 2, 2, 2, 2, 3]);
        assert_eq!(UnsoundSpell::from(3), shown.spell());
    }
}
