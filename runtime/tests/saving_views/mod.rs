//! A view of the app state's saving – the problem bar's line, as an app's
//! core makes it: borrowed from the runtime (`&SaveStanding`), under no
//! model's lock; stale whenever the standing changes.

use amboss_core::{SaveStanding, UnsoundSpell};
use serde::{Deserialize, Serialize};

/// What the bar shows of the saving.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavingLine {
    /// Nothing to show: it saves.
    Hidden,
    /// Everything saved, the storage full.
    StorageFull,
    /// Not saved: the runtime tries again.
    Failing,
    /// Not saved, and paused by the user.
    Paused,
}

/// The saving's line.
#[amboss_generator::view]
pub fn saving_line(saving: &SaveStanding) -> SavingLine {
    match saving {
        SaveStanding::Sound => SavingLine::Hidden,
        SaveStanding::StorageFull => SavingLine::StorageFull,
        SaveStanding::NotSaved(_) => SavingLine::Failing,
        SaveStanding::Paused(_) => SavingLine::Paused,
    }
}

/// Which unsound spell the saving is in, as the line shows it: what the
/// user's "Solved" carries back, so that their claim is of that spell.
#[amboss_generator::view]
pub fn saving_spell(spell: &UnsoundSpell) -> u32 {
    spell.serial()
}
